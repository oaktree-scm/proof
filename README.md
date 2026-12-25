<p align="center">
  <img src="docs/images/banner.svg" alt="Oak: source control, reviews, pipelines and releases. One server, built for people and agents." width="100%">
</p>

<p align="center">
  <b><a href="#quick-start">Quick start</a></b> ·
  <b><a href="#what-it-does">What it does</a></b> ·
  <b><a href="#how-it-fits-together">How it fits together</a></b> ·
  <b><a href="#run-it-for-others">Run it for others</a></b> ·
  <b><a href="#status">Status</a></b>
</p>

Oak keeps source code and everything around it: reviews, issues, pipelines, merge queues, releases and container images. It is one server program and one command, written in Rust, with its own storage and its own protocol. There is no web interface. Everything works from the command line, over an HTTP API, and as tools for AI agents.

<p align="center">
  <img src="docs/images/terminal.svg" alt="A terminal session that edits a file, commits it, lands it, lists the history and undoes a command" width="820">
</p>

## What it does

- **Small steps, no surprises.** There is no staging area. `oak undo` takes back the last command, and when something can't go on, the message says what to do about it.
- **Fetches only what you need.** Check out one folder, or use a virtual checkout that loads each file when it is first read.
- **Keeps what it accepts.** Every record has three copies in a cluster. If a server is lost, another takes over. Damaged objects are found in the background and replaced from a good copy.
- **Lands safely.** Reviews, required checks and per-path approvals go through one gate. The merge queue tests changes together, and Oak can find and undo the change that broke a branch.
- **Runs your pipelines.** Trusted jobs run in a sandbox. Code from strangers gets its own virtual machine.
- **Treats agents as first-class.** Each agent has its own key and limits, and its help is credited in the signed change. `oak mcp` offers the same commands as tools.
- **Signs with post-quantum keys.** Changes and tokens carry ML-DSA-65 and Ed25519 signatures together. Oak's own connections use a hybrid X25519 and ML-KEM-768 key exchange.

## Quick start

You need Linux, Rust 1.100 or newer, and a C compiler.

```sh
cargo build --release
export PATH="$PWD/target/release:$PATH"
```

Start a server for trying things out. It makes its own certificate:

```sh
oak-server run --development --data-dir ./oak-data --listen 127.0.0.1:8443
```

In a second terminal, open the first account. The code makes you the operator of this server:

```sh
export PATH="$PWD/target/release:$PATH"
oak register ana https://localhost:8443 \
  --trust "$PWD/oak-data/development-tls/certificate.pem" \
  --code "$(cat oak-data/operator.code)"
```

Then put a project on it:

```sh
mkdir -p ~/sapling && cd ~/sapling
echo "# Sapling" > README.md
oak init
oak connect ana/sapling --create
oak commit -m "Start"
oak land
```

`oak guide` explains the daily workflow, and `oak commands <words>` finds a command by what it does.

## How it fits together

<p align="center">
  <img src="docs/images/architecture.svg" alt="Clients reach any of three servers, directly or through a cache. Every record is kept three times. Runners take jobs from the servers. File contents live on their disks or in an S3 bucket." width="900">
</p>

| Program | What it is for |
|---|---|
| `oak` | The command people and agents use |
| `oak-server` | The server, alone or as a cluster; also runs as a cache near its users |
| `oak-runner` | Takes pipeline jobs and runs each one isolated |

A single server and a cluster are the same program. Nothing else has to be installed: no database, no message queue.

## Run it for others

The operator guide is part of the server, and tests check that its commands and settings work:

```sh
oak-server guide            # list the topics
oak-server guide cluster    # several servers as one
oak-server guide backups    # back up, restore, practise
oak-server alerts           # alert rules for Prometheus
```

You can also [read it here](crates/oaktree-server/guide).

## Status

Oak is **version 0.1 and has not been used in production**. Before you trust it with anything important, know that:

- it has had no outside security audit or cryptography review;
- it has been tested on one machine, including clusters whose servers are killed and frozen under load, but not across real data centers;
- speed targets are written down in [`limits.toml`](crates/oaktree-bench/limits.toml), and results will be published once the benchmark has been run in full;
- storage formats may still change;
- one file can be up to 16 GiB; larger ones are refused;
- someone who can already read the traffic inside your own network could send one intercepted request again to another server of the cluster, within a minute;
- there are no hooks on your own machine: checks run in pipelines, before landing.

[`parity.json`](parity.json) and [`audit.json`](audit.json) list what Oak promises, and name the test that shows each one.

## Work on Oak

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
```

The tests use [cargo-nextest](https://nexte.st). Those for pipelines and virtual checkouts need `/dev/kvm`, Firecracker, bubblewrap and FUSE, and a guest kernel at `target/guest/vmlinux`; `oak-server guide runners` names the one to use. One test, `a_lost_leader_is_replaced_quickly`, measures time and can miss its limit on a busy disk.

[docs/proof.md](docs/proof.md) says how to run the tests that need a real S3 server or certificate authority, and those that cut the power.

The source has no `unsafe` code and no comments; the build refuses both.

No license has been chosen yet, so the usual copyright rules apply.
