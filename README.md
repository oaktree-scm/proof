<img src="https://raw.githubusercontent.com/oaktree-scm/.github/main/headers/proof.svg">

# proof

Puts the programs of Oak together, tests them as a whole, measures them and makes the releases. [Oak](https://github.com/oaktree-scm) is a source control server: source code, reviews, issues, pipelines and releases in one program.

## Get the programs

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

<p align="center">
  <img src="docs/images/terminal.svg" alt="A terminal session that edits a file, commits it, lands it, lists the history and undoes a command" width="820">
</p>

`oak guide` explains the daily work.

## How it fits together

<p align="center">
  <img src="docs/images/architecture.svg" alt="Clients reach any of three servers, directly or through a cache. Every record is kept three times. Runners take jobs from the servers. File contents live on their disks or in an S3 bucket." width="900">
</p>

## What is in it

| Crate | What is in it |
|---|---|
| `oaktree-programs` | `oak`, `oak-server` and `oak-runner` in one build, and the tests that need them together |
| `oaktree-bench` | The scenarios of `oak-bench` and their [limits](crates/oaktree-bench/limits.toml): speed, power loss, distance, lost leaders |
| `oaktree-release` | Builds, signs and reproduces a release |

[`parity.json`](parity.json) and [`audit.json`](audit.json) list what Oak promises and name the test that shows each one, in any of the repositories. A test checks that they exist. [How Oak is tested](docs/proof.md) says how to run what needs more than this machine, and what has not been shown.

## Work on it

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
```

The tests use [cargo-nextest](https://nexte.st). Those in [`tests/runner`](crates/oaktree-programs/tests/runner) give real jobs to a runner. They need `/dev/kvm`, Firecracker, bubblewrap, FUSE, a systemd user session and a guest kernel at `target/guest/vmlinux`; [How Oak is tested](docs/proof.md#with-real-jobs) says more. CI leaves out exactly those and runs all others:

```sh
cargo nextest run --workspace -E 'not binary(runner)'
```

The source has no `unsafe` code and no comments; [guard](https://github.com/oaktree-scm/guard) makes the build refuse both.

Oak is version 0.1 and has not been used in production. No license has been chosen yet, so the usual copyright rules apply. Found a security problem? [Report it privately](https://github.com/oaktree-scm/.github/blob/main/SECURITY.md).
