//! Turns the command line into the processes to run.

use crate::releases;
use clap::{Args, ValueEnum};
use eyre::{Context, bail};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, ValueEnum)]
pub enum Network {
    Mainnet,
    Sepolia,
    Hoodi,
}

impl Network {
    pub fn name(self) -> &'static str {
        match self {
            Self::Mainnet => "mainnet",
            Self::Sepolia => "sepolia",
            Self::Hoodi => "hoodi",
        }
    }

    fn checkpoint_sync_url(self) -> &'static str {
        match self {
            Self::Mainnet => "https://beaconstate.ethstaker.cc",
            Self::Sepolia => "https://checkpoint-sync.sepolia.ethpandaops.io",
            Self::Hoodi => "https://checkpoint-sync.hoodi.ethpandaops.io",
        }
    }
}

#[derive(Args)]
pub struct DataArgs {
    /// Network to follow
    #[arg(long, value_enum)]
    pub network: Network,
    /// Where chain data and downloaded binaries go [default: ~/.ethrex-stack]
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
}

impl DataArgs {
    pub fn root(&self) -> eyre::Result<PathBuf> {
        match &self.data_dir {
            Some(dir) => Ok(std::path::absolute(dir)?),
            None => {
                let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
                let home = home.ok_or_else(|| eyre::eyre!("HOME is not set; pass --data-dir"))?;
                Ok(Path::new(&home).join(".ethrex-stack"))
            }
        }
    }

    pub fn network_dir(&self) -> eyre::Result<PathBuf> {
        Ok(self.root()?.join(self.network.name()))
    }
}

#[derive(Args)]
pub struct UpArgs {
    #[command(flatten)]
    pub data: DataArgs,
    /// Print the commands without downloading or running anything
    #[arg(long)]
    pub dry_run: bool,
    /// Beacon API to fetch the starting state from, on a fresh data directory
    #[arg(long)]
    pub checkpoint_sync_url: Option<String>,

    /// Beacon API port, on localhost
    #[arg(long, default_value_t = 5052)]
    pub beacon_port: u16,
    /// Execution JSON-RPC port, on localhost
    #[arg(long, default_value_t = 8545)]
    pub rpc_port: u16,

    /// Run the validator client with the keystores in this directory
    #[arg(long, requires = "secrets_dir", requires = "fee_recipient")]
    pub validators_dir: Option<PathBuf>,
    /// Directory with one password file per keystore
    #[arg(long, requires = "validators_dir")]
    pub secrets_dir: Option<PathBuf>,
    /// Address that receives the fees of the blocks you propose
    #[arg(long, requires = "validators_dir", value_parser = parse_address)]
    pub fee_recipient: Option<String>,
    /// DANGEROUS: accept keys with no slashing-protection record. Only for keys
    /// that have signed nothing, anywhere, for at least two epochs
    #[arg(long, requires = "validators_dir")]
    pub init_slashing_protection: bool,

    /// MEV relay for Commit-Boost, as https://0xPUBKEY@host. Repeat for several
    #[arg(long = "relay", requires = "validators_dir", value_parser = parse_relay)]
    pub relays: Vec<String>,
    /// Build every block locally instead of running Commit-Boost
    #[arg(long, requires = "validators_dir", conflicts_with = "relays")]
    pub no_commit_boost: bool,
    /// Commit-Boost port, on localhost
    #[arg(long, default_value_t = 18550)]
    pub commit_boost_port: u16,

    /// Run the explorer from this ethrex-scan binary, which has no releases yet
    #[arg(long, value_name = "ETHREX_SCAN_BINARY")]
    pub explorer: Option<PathBuf>,
    /// Explorer port, on localhost
    #[arg(long, default_value_t = 3000)]
    pub explorer_port: u16,

    /// Extra arguments for `ethlambda beacon`
    #[arg(last = true)]
    pub node_args: Vec<OsString>,
}

fn parse_address(value: &str) -> Result<String, String> {
    match value.strip_prefix("0x").map(hex::decode) {
        Some(Ok(bytes)) if bytes.len() == 20 && bytes.iter().any(|byte| *byte != 0) => {
            Ok(value.to_owned())
        }
        _ => Err("expected a non-zero address: 0x and 40 hex digits".to_owned()),
    }
}

fn parse_relay(value: &str) -> Result<String, String> {
    let rest = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    let key = rest
        .and_then(|rest| rest.split_once('@'))
        .filter(|(_, host)| !host.is_empty())
        .and_then(|(key, _)| key.strip_prefix("0x"));
    match key.map(hex::decode) {
        Some(Ok(bytes)) if bytes.len() == 48 => Ok(value.to_owned()),
        _ => Err("expected https://0xPUBKEY@host, with a 48-byte public key".to_owned()),
    }
}

/// One child process.
#[derive(Debug)]
pub struct Process {
    pub name: &'static str,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(&'static str, OsString)>,
}

pub struct Plan {
    /// Started in this order and stopped in reverse. The node is first.
    pub processes: Vec<Process>,
    /// Contents of Commit-Boost's config file, when it runs.
    pub commit_boost_config: Option<String>,
}

macro_rules! args {
    ($($arg:expr),* $(,)?) => { vec![$(OsString::from($arg)),*] };
}

pub fn commit_boost_config_path(network_dir: &Path) -> PathBuf {
    network_dir.join("commit-boost.toml")
}

pub fn plan(up: &UpArgs) -> eyre::Result<Plan> {
    let bin_dir = up.data.root()?.join("bin");
    let network_dir = up.data.network_dir()?;
    let network = up.data.network;
    let ethlambda = releases::ETHLAMBDA.binary(&bin_dir);
    let beacon_url = format!("http://127.0.0.1:{}", up.beacon_port);
    let commit_boost_url = format!("http://127.0.0.1:{}", up.commit_boost_port);

    let commit_boost = up.validators_dir.is_some() && !up.no_commit_boost;
    if commit_boost && up.relays.is_empty() {
        bail!(
            "the validator uses Commit-Boost by default, which needs at least one --relay; \
             pass --no-commit-boost to build every block locally"
        );
    }

    let mut node = args![
        "beacon",
        "--network",
        network.name(),
        "--data-dir",
        network_dir.join("node"),
        "--checkpoint-sync-url",
        up.checkpoint_sync_url
            .as_deref()
            .unwrap_or(network.checkpoint_sync_url()),
        "--api-port",
        up.beacon_port.to_string(),
        "--ethrex.http-port",
        up.rpc_port.to_string(),
    ];
    if commit_boost {
        node.extend(args!["--builder", &commit_boost_url]);
    }
    node.extend(up.node_args.iter().cloned());

    let mut processes = vec![Process {
        name: "node",
        program: ethlambda.clone(),
        args: node,
        env: vec![],
    }];

    let mut commit_boost_config = None;
    if commit_boost {
        commit_boost_config = Some(render_commit_boost_config(up));
        processes.push(Process {
            name: "commit-boost",
            program: releases::COMMIT_BOOST.binary(&bin_dir),
            args: args!["pbs"],
            env: vec![("CB_CONFIG", commit_boost_config_path(&network_dir).into())],
        });
    }

    if let (Some(validators), Some(secrets), Some(fee_recipient)) =
        (&up.validators_dir, &up.secrets_dir, &up.fee_recipient)
    {
        let mut validator = args![
            "validator",
            "--network",
            network.name(),
            "--beacon-nodes",
            &beacon_url,
            "--validators-dir",
            std::path::absolute(validators)?,
            "--secrets-dir",
            std::path::absolute(secrets)?,
            "--suggested-fee-recipient",
            fee_recipient,
        ];
        if commit_boost {
            validator.extend(args!["--builder-proposals"]);
        }
        if up.init_slashing_protection {
            validator.extend(args!["--init-slashing-protection"]);
        }
        processes.push(Process {
            name: "validator",
            program: ethlambda,
            args: validator,
            env: vec![],
        });
    }

    if let Some(explorer) = &up.explorer {
        processes.push(Process {
            name: "explorer",
            program: explorer
                .canonicalize()
                .wrap_err_with(|| format!("--explorer {}", explorer.display()))?,
            args: args![
                "--bind",
                format!("127.0.0.1:{}", up.explorer_port),
                "--ethrex-rpc",
                format!("http://127.0.0.1:{}", up.rpc_port),
                "--ethlambda-beacon",
                &beacon_url,
            ],
            env: vec![],
        });
    }

    Ok(Plan {
        processes,
        commit_boost_config,
    })
}

fn render_commit_boost_config(up: &UpArgs) -> String {
    let mut config = format!(
        "# Written by ethrex-stack on every start; edits are lost.\n\
         chain = \"{}\"\n\n[pbs]\nhost = \"127.0.0.1\"\nport = {}\n",
        up.data.network.name(),
        up.commit_boost_port
    );
    for relay in &up.relays {
        // A JSON string is a valid TOML basic string.
        let url = serde_json::Value::from(relay.as_str());
        config.push_str(&format!("\n[[relays]]\nurl = {url}\n"));
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        up: UpArgs,
    }

    const VALIDATOR: &[&str] = &[
        "--validators-dir",
        "/keys",
        "--secrets-dir",
        "/secrets",
        "--fee-recipient",
        "0x00000000000000000000000000000000000000aa",
    ];

    fn parse(extra: &[&str]) -> Result<UpArgs, clap::Error> {
        let base = ["up", "--network", "hoodi", "--data-dir", "/data"];
        Cli::try_parse_from(base.iter().chain(extra)).map(|cli| cli.up)
    }

    fn names(plan: &Plan) -> Vec<&str> {
        plan.processes.iter().map(|process| process.name).collect()
    }

    fn has(process: &Process, arg: &str) -> bool {
        process.args.iter().any(|value| value == arg)
    }

    fn relay() -> String {
        format!("https://0x{}@relay.example", "ab".repeat(48))
    }

    #[test]
    fn a_plain_node_is_one_process() {
        let plan = plan(&parse(&[]).unwrap()).unwrap();
        assert_eq!(names(&plan), ["node"]);
        assert!(!has(&plan.processes[0], "--builder"));
    }

    #[test]
    fn a_validator_needs_a_relay_or_an_explicit_opt_out() {
        assert!(plan(&parse(VALIDATOR).unwrap()).is_err());

        let local = [VALIDATOR, &["--no-commit-boost"]].concat();
        let local = plan(&parse(&local).unwrap()).unwrap();
        assert_eq!(names(&local), ["node", "validator"]);
        assert!(!has(&local.processes[0], "--builder"));
        assert!(!has(&local.processes[1], "--builder-proposals"));
    }

    #[test]
    fn commit_boost_is_wired_to_the_node_and_the_validator() {
        let relay = relay();
        let args = [VALIDATOR, &["--relay", &relay]].concat();
        let plan = plan(&parse(&args).unwrap()).unwrap();
        assert_eq!(names(&plan), ["node", "commit-boost", "validator"]);
        assert!(has(&plan.processes[0], "http://127.0.0.1:18550"));
        assert!(has(&plan.processes[2], "--builder-proposals"));
        assert!(!has(&plan.processes[2], "--init-slashing-protection"));
        assert!(plan.commit_boost_config.unwrap().contains(&relay));
    }

    #[test]
    fn bad_input_is_refused() {
        assert!(parse(&["--validators-dir", "/keys"]).is_err());
        assert!(parse(&["--relay", &relay()]).is_err());
        assert!(parse_relay("https://relay.example").is_err());
        assert!(parse_address(&format!("0x{}", "00".repeat(20))).is_err());
    }

    #[test]
    fn extra_arguments_reach_the_node() {
        let plan = plan(&parse(&["--", "--supernode"]).unwrap()).unwrap();
        assert!(has(&plan.processes[0], "--supernode"));
    }
}
