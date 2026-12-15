//! Checks a running node over its local APIs.

use crate::plan::DataArgs;
use crate::supervisor::{PORTS_FILE, Ports};
use eyre::{Context, OptionExt};
use serde_json::{Value, json};
use std::ffi::CString;
use std::net::UdpSocket;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const GIB: u64 = 1 << 30;
const MIN_FREE: u64 = 50 * GIB;
const MAX_CLOCK_OFFSET: f64 = 0.5;

#[derive(Debug, PartialEq)]
enum Finding {
    Good(String),
    /// What is wrong, and what to do about it
    Bad(String, &'static str),
}

use Finding::{Bad, Good};

/// Prints every finding. `Ok(true)` means nothing is wrong.
pub fn run(args: &DataArgs) -> eyre::Result<bool> {
    let dir = args.network_dir()?;
    let ports = std::fs::read(dir.join(PORTS_FILE)).wrap_err_with(|| {
        format!(
            "no node has run in {}; start one with `ethrex-stack up`",
            dir.display()
        )
    })?;
    let ports: Ports = serde_json::from_slice(&ports)?;
    let http: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();

    let beacon = |path: &str| -> eyre::Result<Value> {
        let url = format!("http://127.0.0.1:{}{path}", ports.beacon);
        Ok(http.get(&url).call()?.body_mut().read_json()?)
    };
    let rpc = |method: &str| -> eyre::Result<Value> {
        let url = format!("http://127.0.0.1:{}", ports.rpc);
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": []});
        let answer: Value = http.post(&url).send_json(request)?.body_mut().read_json()?;
        answer
            .get("result")
            .cloned()
            .ok_or_else(|| eyre::eyre!("{method} answered {answer}"))
    };

    let findings = [
        consensus_sync(beacon("/eth/v1/node/syncing")),
        peers(
            "consensus",
            beacon("/eth/v1/node/peer_count")
                .and_then(|answer| decimal(&answer["data"]["connected"])),
        ),
        execution_sync(rpc("eth_syncing")),
        peers(
            "execution",
            rpc("net_peerCount").and_then(|count| quantity(&count)),
        ),
        disk(free_space(&dir)),
        clock(clock_offset()),
    ];
    for finding in &findings {
        match finding {
            Good(what) => println!("ok    {what}"),
            Bad(what, fix) => println!("FAIL  {what}\n      {fix}"),
        }
    }
    Ok(findings.iter().all(|finding| matches!(finding, Good(_))))
}

fn decimal(value: &Value) -> eyre::Result<u64> {
    Ok(value.as_str().ok_or_eyre("expected a string")?.parse()?)
}

fn quantity(value: &Value) -> eyre::Result<u64> {
    let digits = value.as_str().and_then(|text| text.strip_prefix("0x"));
    Ok(u64::from_str_radix(
        digits.ok_or_eyre("expected a hex quantity")?,
        16,
    )?)
}

/// Judged on the distance: ethlambda's `is_syncing` can read false while it
/// is still catching up.
fn consensus_sync(answer: eyre::Result<Value>) -> Finding {
    let read = |answer: Value| -> eyre::Result<(u64, u64, bool)> {
        let data = &answer["data"];
        Ok((
            decimal(&data["head_slot"])?,
            decimal(&data["sync_distance"])?,
            data["el_offline"].as_bool().unwrap_or(false),
        ))
    };
    match answer.and_then(read) {
        Err(error) => Bad(
            format!("consensus: the Beacon API does not answer ({error:#})"),
            "Is `ethrex-stack up` running? A first start downloads a state before it answers.",
        ),
        Ok((_, _, true)) => Bad(
            "consensus: the execution client is offline".to_owned(),
            "Look for ethrex errors in the node's log.",
        ),
        Ok((head, distance, false)) if distance > 8 => Bad(
            format!("consensus: {distance} slots behind, at slot {head}"),
            "Normal while catching up. If the distance does not shrink, check peers.",
        ),
        Ok((head, _, false)) => Good(format!("consensus: synced, at slot {head}")),
    }
}

fn execution_sync(answer: eyre::Result<Value>) -> Finding {
    match answer {
        Err(error) => Bad(
            format!("execution: JSON-RPC does not answer ({error:#})"),
            "Is `ethrex-stack up` running?",
        ),
        Ok(Value::Bool(false)) => Good("execution: synced".to_owned()),
        Ok(progress) => Bad(
            format!("execution: syncing ({progress})"),
            "Normal on a first start: hours on mainnet. Validators cannot work until it ends.",
        ),
    }
}

fn peers(layer: &str, count: eyre::Result<u64>) -> Finding {
    match count {
        Ok(count) if count >= 5 => Good(format!("{layer}: {count} peers")),
        Ok(count) => Bad(
            format!("{layer}: only {count} peers"),
            "Normal for the first minutes. If it lasts, open ports 9000/udp, 9001/tcp+udp and 30303/tcp+udp.",
        ),
        Err(error) => Bad(
            format!("{layer}: peer count unknown ({error:#})"),
            "Is `ethrex-stack up` running?",
        ),
    }
}

fn disk(free: eyre::Result<u64>) -> Finding {
    match free {
        Ok(free) if free >= MIN_FREE => Good(format!("disk: {} GiB free", free / GIB)),
        Ok(free) => Bad(
            format!("disk: only {} GiB free", free / GIB),
            "Free some space before the databases fill the disk.",
        ),
        Err(error) => Bad(
            format!("disk: free space unknown ({error:#})"),
            "Check it with `df`.",
        ),
    }
}

#[allow(clippy::unnecessary_cast)] // the field widths differ between platforms
fn free_space(path: &Path) -> eyre::Result<u64> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: statvfs is plain data, and is written before it is read.
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stats) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(stats.f_bavail as u64 * stats.f_frsize as u64)
}

fn clock(offset: eyre::Result<f64>) -> Finding {
    const FIX: &str = "Turn on time synchronization (chrony or systemd-timesyncd).";
    match offset {
        Ok(offset) if offset.abs() <= MAX_CLOCK_OFFSET => {
            Good(format!("clock: {:.0} ms off", offset.abs() * 1000.0))
        }
        Ok(offset) => Bad(format!("clock: {:.1} s off", offset.abs()), FIX),
        Err(error) => Bad(
            format!("clock: could not ask an NTP server ({error:#})"),
            FIX,
        ),
    }
}

/// One SNTP exchange. Seconds the local clock is behind the server.
fn clock_offset() -> eyre::Result<f64> {
    const NTP_TO_UNIX: f64 = 2_208_988_800.0;
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
    };
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.connect("pool.ntp.org:123")?;
    let mut packet = [0u8; 48];
    packet[0] = 0x23; // version 4, client
    let sent = now()?;
    socket.send(&packet)?;
    eyre::ensure!(socket.recv(&mut packet)? == 48, "short answer");
    let received = now()?;
    eyre::ensure!(packet[1] != 0, "the server refused");
    let time = |at: usize| {
        let word = |at: usize| {
            f64::from(u32::from_be_bytes([
                packet[at],
                packet[at + 1],
                packet[at + 2],
                packet[at + 3],
            ]))
        };
        word(at) + word(at + 4) / 2f64.powi(32) - NTP_TO_UNIX
    };
    Ok(((time(32) - sent) + (time(40) - received)) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syncing(distance: &str) -> eyre::Result<Value> {
        Ok(json!({"data": {
            "head_slot": "100", "sync_distance": distance,
            "is_syncing": false, "el_offline": false
        }}))
    }

    #[test]
    fn a_node_far_behind_is_reported_even_if_it_says_it_is_synced() {
        assert!(matches!(consensus_sync(syncing("500")), Bad(..)));
        assert!(matches!(consensus_sync(syncing("1")), Good(_)));
        assert!(matches!(consensus_sync(Ok(json!({}))), Bad(..)));
    }

    #[test]
    fn execution_is_synced_only_when_it_says_false() {
        assert!(matches!(execution_sync(Ok(json!(false))), Good(_)));
        let progress = json!({"currentBlock": "0x1"});
        assert!(matches!(execution_sync(Ok(progress)), Bad(..)));
    }

    #[test]
    fn quantities_are_hex() {
        assert_eq!(quantity(&json!("0x1f")).unwrap(), 31);
        assert!(quantity(&json!(31)).is_err());
    }
}
