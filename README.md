# ethrex-stack

A complete Ethereum node in one program, set up, run, checked and upgraded
with one command:

- [ethrex](https://github.com/lambdaclass/ethrex), the execution client
- [ethlambda](https://github.com/lambdaclass/ethlambda), the consensus client
  and validator client
- [ethrexdb](https://github.com/lambdaclass/ethrexdb), the state database
  under ethrex, built only for Ethereum's state
- [ethrex-scan](https://github.com/lambdaclass/ethrex-scan), a block explorer
  served by the node itself
- [Commit-Boost](https://github.com/Commit-Boost/commit-boost-client), the
  validator sidecar for MEV-Boost and other proposer commitments, on by
  default when the validator runs
- Later: [Lambda VM](https://github.com/yetanotherco/lambda_vm), to prove the
  blocks the node executes

## Status

First version, 0.1.0: `up` and `doctor` work. Tried on Hoodi only, and never
with an active validator. Do not stake real ETH with it yet.

| Part | Today |
|---|---|
| ethrex + ethlambda | One process, from the ethlambda v2.0.1 release |
| Validator client | A second process, from the same binary |
| Commit-Boost | A separate process, v0.11.1, on by default with a validator |
| ethrex-scan | A separate process, from a binary you build: it has no releases yet |
| ethrexdb | Not yet: ethrex uses its own RocksDB storage |
| `upgrade`, `import`, systemd unit | Not yet |

## Use it

It runs on Linux (x86-64 with AVX2, or arm64; glibc 2.35 or newer) and on Apple
silicon. Build it with a recent stable Rust:

```sh
cargo install --locked --git https://github.com/lambdaclass/ethrex-stack

ethrex-stack up --network hoodi       # execution + consensus
ethrex-stack doctor --network hoodi   # from another terminal
```

`up` downloads the pinned releases, checks their SHA-256 against the ones
compiled in, and runs until Ctrl-C. Everything lives in `~/.ethrex-stack`, or
in `--data-dir`. The APIs listen on localhost: Beacon API on 5052, execution
JSON-RPC on 8545. `--dry-run` prints the commands it would run. Arguments after
`--` go to `ethlambda beacon`.

If the node stops, `ethrex-stack` stops the rest and exits with an error, so
run it under something that restarts it. It restarts the other processes itself.

### With a validator

```sh
ethrex-stack up --network mainnet \
  --validators-dir validators --secrets-dir secrets \
  --fee-recipient 0xYOUR_ADDRESS \
  --relay https://0xPUBKEY@relay.example
```

The directories use Lighthouse's layout. **Never run a key in two places: it
gets slashed.** A key with no slashing-protection record is refused; bring its
history with `ethlambda slashing-protection import`.

There is no default relay, since which relays to trust is the operator's
choice. Pass one `--relay` or more, or `--no-commit-boost` to build every block
locally.

Relays stop mattering at the Gloas fork: ethlambda v2.0.1 then takes bids from
gossip and the Beacon API instead of a relay. Sepolia is past that fork, and
Hoodi reaches it on 2026-12-15, so there Commit-Boost runs but gets no bids to
fetch.

### With the explorer

```sh
ethrex-stack up --network hoodi --explorer path/to/ethrex-scan  # on port 3000
```

## Why

Since the Merge, running Ethereum takes three programs from up to three teams:
an execution client, a consensus client and a validator client. They have to
share a JWT secret, agree on ports, find a checkpoint sync URL and be upgraded
in step. Setup tools such as Sedge generate a Docker Compose file for any mix of
clients and stop there: the operator owns upgrades, debugging and migration.

LambdaClass writes all three, so the node can ship as one process with one
config file, and the tool can keep working after the first start.

The pitch to operators: one program, one config file, and a switch from your
current client in five minutes. Operators move from a client they already run,
so migration matters more than a fresh install. For large staking operators
that convenience is part of what decides which client they run;
`lambdaclass/staker-intelligence` researches who they are.

## Where it is going

The design; [Status](#status) says what exists.

1. **One command, one process.** ethrex runs inside the consensus client's
   process and the Engine API is an in-process call, so there is no JWT secret,
   no Engine API port and no Docker. Checkpoint sync is on by default.
2. **Moving from another client is one command.** Import EIP-2335 keystores and
   EIP-3076 slashing-protection history from Lighthouse, Prysm, Teku, Nimbus or
   Lodestar. ethlambda already reads the Lighthouse keystore layout and has
   `ethlambda slashing-protection import`; `ethrex-stack import` drives them and
   refuses to start a key still active in another client. Keys held in a
   remote signer (Web3Signer) stay there; ethlambda already signs through one.
3. **The whole lifecycle, not just setup.**
   - `ethrex-stack doctor`: sync state, peer count, clock drift, disk headroom, missed
     duties, and what to do about each.
   - `ethrex-stack upgrade`: a verified release download, a stop and a restart, and
     a rollback if the new version does not come up healthy.
   - Writes and installs a systemd unit.
4. **Commit-Boost by default.** With a validator, ethlambda's builder flags
   point at Commit-Boost's PBS module, which talks to the relays. It is a
   separate process today. Commit-Boost is Rust too, so running it inside the
   node process may be possible; nobody has tried. Its other modules, such as
   preconfirmations and inclusion lists, stay opt-in.
5. **An explorer on your own node.** ethrex-scan reads ethrex and ethlambda
   over their local APIs today, and the node's store directly later, so an operator
   sees their own chain without trusting a third-party explorer.
6. **Proving, later.** Once Lambda VM is ready, the node can prove the blocks
   it executes and publish the proofs.
7. **Installs the ways operators already use.** The ethrex APT repo, the
   DAppNode package, a Nix flake and a `curl | sh` installer.

## What it does not do

- **No protocol code.** Execution stays in ethrex and consensus in ethlambda,
  each usable on its own and with other teams' clients.
- **No other teams' clients.** Supporting every client is what makes a generic
  tool shallow. Pair ethrex or ethlambda with another client the usual way.
- **No builder or relay.** Different people run those. This repo is
  what one staker or RPC operator runs on one machine.

## Why a separate repo

ethlambda depends on ethrex: its workspace pins ethrex to one revision for the
embedded execution client, shared types, crypto, config and discovery. If the
ethrex repo also depended on ethlambda, each would pin the other, a build would
carry two copies of ethrex whose types do not match, and every release would
need both repos moved together.

This repo sits above both, pins one ethrex and one ethlambda that are known to
work together, and is the release operators install.

## Next: start ethrex from a library

ethlambda's `crates/execution/ethrex` repeats ethrex's startup (`init_l1`,
`init_rpc_api`, `init_network`, `server_shutdown` in `cmd/ethrex/`) because
`init_l1` builds its RPC context inside `bind_api` and never returns it. Every
ethrex bump means re-diffing that copy by hand.

The change belongs in ethrex: a public "start a node in-process" API that
returns the RPC context and a shutdown handle that stops requests before the
store flushes. ethlambda calls it and the copy goes away. This repo can call it
too once ethlambda's node is also a library; today it runs ethlambda's binary.

## Open questions

- **Config format.** One file covering both clients' flags, with the clients'
  own flags still accepted for anything it does not cover.
- **Upgrade trust.** How releases are signed and verified before `upgrade`
  installs one.

## License

Dual-licensed under MIT or Apache-2.0, at your option. ethrex is Apache-2.0
and ethlambda is MIT.
