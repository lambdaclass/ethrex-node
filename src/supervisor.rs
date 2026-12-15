//! Starts the processes, keeps them running and stops them cleanly.

use crate::plan::{self, Process, UpArgs};
use crate::releases;
use eyre::{Context, bail};
use signal_hook::consts::{SIGINT, SIGTERM};
use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(200);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// A process that ran this long before it stopped starts over at no backoff.
const STABLE: Duration = Duration::from_secs(300);
/// The node flushes its databases on the way out, so it gets longest.
const NODE_STOP: Duration = Duration::from_secs(180);
const OTHER_STOP: Duration = Duration::from_secs(20);

/// Ports of the running node, for `doctor`.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Ports {
    pub beacon: u16,
    pub rpc: u16,
}

pub const PORTS_FILE: &str = "ports.json";

struct Running {
    process: Process,
    child: Option<Child>,
    started: Instant,
    backoff: Duration,
}

pub fn up(args: &UpArgs) -> eyre::Result<()> {
    let plan = plan::plan(args)?;
    if args.dry_run {
        for process in &plan.processes {
            print!("{}:", process.name);
            for (key, value) in &process.env {
                print!(" {key}={}", value.display());
            }
            print!(" {}", process.program.display());
            for arg in &process.args {
                print!(" {}", arg.display());
            }
            println!();
        }
        return Ok(());
    }

    let network_dir = args.data.network_dir()?;
    fs::create_dir_all(&network_dir)
        .wrap_err_with(|| format!("creating {}", network_dir.display()))?;
    let lock = File::create(network_dir.join("lock"))?;
    if lock.try_lock().is_err() {
        bail!(
            "another ethrex-stack is running in {}",
            network_dir.display()
        );
    }

    // Registered before the downloads, so a signal during one is not lost.
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        // A second signal, sent while the first is being handled, exits at once.
        signal_hook::flag::register_conditional_shutdown(signal, 1, Arc::clone(&stop))?;
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }

    let bin_dir = args.data.root()?.join("bin");
    releases::ETHLAMBDA.install(&bin_dir)?;
    if let Some(config) = &plan.commit_boost_config {
        releases::COMMIT_BOOST.install(&bin_dir)?;
        fs::write(plan::commit_boost_config_path(&network_dir), config)?;
    }
    let ports = Ports {
        beacon: args.beacon_port,
        rpc: args.rpc_port,
    };
    fs::write(network_dir.join(PORTS_FILE), serde_json::to_vec(&ports)?)?;

    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    supervise(plan.processes, &stop)
}

/// The first process is the node: when it stops, so does everything. Any other
/// process is started again, waiting longer after each quick failure.
fn supervise(processes: Vec<Process>, stop: &AtomicBool) -> eyre::Result<()> {
    let mut running: Vec<Running> = Vec::new();
    let mut result = Ok(());
    for process in processes {
        match start(&process) {
            Ok(child) => running.push(Running {
                process,
                child: Some(child),
                started: Instant::now(),
                backoff: Duration::ZERO,
            }),
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }

    while result.is_ok() && !stop.load(Ordering::Relaxed) {
        for (index, entry) in running.iter_mut().enumerate() {
            if let Err(error) = check(entry, index == 0) {
                result = Err(error);
                break;
            }
        }
        sleep(POLL);
    }

    eprintln!("ethrex-stack: stopping");
    for (index, entry) in running.iter_mut().enumerate().rev() {
        let limit = if index == 0 { NODE_STOP } else { OTHER_STOP };
        if let Some(child) = &mut entry.child
            && let Err(error) = terminate(child, limit)
        {
            eprintln!("ethrex-stack: stopping {}: {error}", entry.process.name);
        }
    }
    result
}

fn check(entry: &mut Running, is_node: bool) -> eyre::Result<()> {
    let name = entry.process.name;
    if let Some(child) = &mut entry.child {
        let Some(status) = child.try_wait()? else {
            return Ok(());
        };
        if is_node {
            bail!("the node stopped: {status}");
        }
        if entry.started.elapsed() >= STABLE {
            entry.backoff = Duration::ZERO;
        }
        entry.backoff = (entry.backoff * 2).clamp(Duration::from_secs(1), MAX_BACKOFF);
        eprintln!(
            "ethrex-stack: {name} stopped ({status}), starting it again in {}s",
            entry.backoff.as_secs()
        );
        entry.child = None;
        entry.started = Instant::now();
    } else if entry.started.elapsed() >= entry.backoff {
        entry.child = Some(start(&entry.process)?);
        entry.started = Instant::now();
    }
    Ok(())
}

/// Must be called from the main thread: Linux sends the parent-death signal
/// when the thread that started the child exits.
fn start(process: &Process) -> eyre::Result<Child> {
    eprintln!("ethrex-stack: starting {}", process.name);
    let mut command = Command::new(&process.program);
    command
        .args(&process.args)
        .envs(process.env.iter().map(|(key, value)| (key, value)))
        // Out of the terminal's process group, so Ctrl-C reaches only
        // ethrex-stack, which then stops everything in order.
        .process_group(0);
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe and touches no memory of ours.
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
        .spawn()
        .wrap_err_with(|| format!("starting {} ({})", process.name, process.program.display()))
}

fn terminate(child: &mut Child, limit: Duration) -> eyre::Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    // SAFETY: the child is not reaped yet, so the pid is still its own.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let deadline = Instant::now() + limit;
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            bail!("did not stop within {}s, killed", limit.as_secs());
        }
        sleep(POLL);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(name: &'static str, script: &str) -> Process {
        Process {
            name,
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            env: vec![],
        }
    }

    #[test]
    fn the_node_stopping_stops_everything() {
        let begin = Instant::now();
        let processes = vec![shell("node", "sleep 1; exit 3"), shell("other", "sleep 60")];
        let error = supervise(processes, &AtomicBool::new(false)).unwrap_err();
        assert!(error.to_string().contains("the node stopped"));
        assert!(begin.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn another_process_is_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let script = format!("echo run >> {}", log.display());
        let processes = vec![shell("node", "sleep 4"), shell("other", &script)];
        assert!(supervise(processes, &AtomicBool::new(false)).is_err());
        assert!(fs::read_to_string(log).unwrap().lines().count() >= 2);
    }

    #[test]
    fn a_signal_stops_the_node_cleanly() {
        let stop = AtomicBool::new(true);
        supervise(vec![shell("node", "sleep 60")], &stop).unwrap();
    }
}
