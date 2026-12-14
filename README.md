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

```sh
ethrex up --network mainnet              # full node: execution + consensus
ethrex up --network mainnet --validator  # plus the validator client
ethrex up --network mainnet --explorer   # plus ethrex-scan
ethrex doctor                            # is the node healthy, and if not, why
ethrex upgrade                           # move to a new release, with rollback
ethrex import --from lighthouse <dir>    # bring keys and slashing history over
```

Status: design. No code yet.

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

## What it does

1. **One command, one process.** ethrex runs inside the consensus client's
   process and the Engine API is an in-process call, so there is no JWT secret,
   no Engine API port and no Docker. Checkpoint sync is on by default.
2. **Moving from another client is one command.** Import EIP-2335 keystores and
   EIP-3076 slashing-protection history from Lighthouse, Prysm, Teku, Nimbus or
   Lodestar. ethlambda already reads the Lighthouse keystore layout and has
   `ethlambda slashing-protection import`; `ethrex import` drives them and
   refuses to start a key still active in another client. Keys held in a
   remote signer (Web3Signer) stay there; ethlambda already signs through one.
3. **The whole lifecycle, not just setup.**
   - `ethrex doctor`: sync state, peer count, clock drift, disk headroom, missed
     duties, and what to do about each.
   - `ethrex upgrade`: a verified release download, a stop and a restart, and
     a rollback if the new version does not come up healthy.
   - Writes and installs a systemd unit.
4. **Commit-Boost by default.** With `--validator`, ethlambda's builder flags
   point at Commit-Boost's PBS module, which talks to the relays, so MEV-Boost
   works with no extra setup. Commit-Boost is Rust like the rest of the stack,
   so its PBS module runs inside the node process instead of as another
   container. The relay list ships with sensible defaults. Other Commit-Boost
   modules, such as preconfirmations and inclusion lists, are opt-in.
   `--no-commit-boost` builds blocks locally instead.
5. **An explorer on your own node.** ethrex-scan reads ethrex and ethlambda
   over local IPC today, and the node's store directly later, so an operator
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

## Before the first code

ethlambda's `crates/execution/ethrex` repeats ethrex's startup (`init_l1`,
`init_rpc_api`, `init_network`, `server_shutdown` in `cmd/ethrex/`) because
`init_l1` builds its RPC context inside `bind_api` and never returns it. Every
ethrex bump means re-diffing that copy by hand.

The first change is in ethrex: a public "start a node in-process" API that
returns the RPC context and a shutdown handle that stops requests before the
store flushes. ethlambda and this repo both call it, and the copy goes away.

## Open questions

- **Binary names.** Operators type `ethrex`. When the full node and the
  execution-only build are both installed, the execution-only one needs another
  name (for example `ethrex-el`).
- **Config format.** One file covering both clients' flags, with the clients'
  own flags still accepted for anything it does not cover.
- **Upgrade trust.** How releases are signed and verified before `upgrade`
  installs one.

## License

Dual-licensed under MIT or Apache-2.0, at your option. ethrex is Apache-2.0
and ethlambda is MIT.
