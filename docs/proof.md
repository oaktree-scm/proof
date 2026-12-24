# How Oak is tested

`cargo nextest run --workspace` runs everything that needs only this machine. [`audit.json`](../audit.json) and [`parity.json`](../parity.json) say which test shows which promise, and a test checks that those names exist.

Some proof needs more than that. This page says what, and how to run it.

## Against a real S3 server

The ordinary tests use a small stand-in for S3. To use a real server, make a bucket called `contents` that the key `oak-test-key` with the secret `not a real secret` may use, and name the server:

```sh
OAK_TEST_BUCKET=http://127.0.0.1:8333 \
  cargo nextest run -p oaktree-server --run-ignored only -E 'test(real_bucket)'
```

One test stores contents in the bucket, reads them back after the server lost its own copy, and removes only what is unused. The other backs a cluster up into the bucket and restores it from there. They were last run against SeaweedFS 4.52.

## Against a real certificate authority

[Pebble](https://github.com/letsencrypt/pebble) is the authority that Let's Encrypt gives out for testing. The test starts it, gets a certificate from it, and keeps asking the server for more than one certificate lifetime while it is renewed:

```sh
OAK_TEST_PEBBLE=/path/to/pebble \
  cargo nextest run -p oaktree-server --run-ignored only -E 'test(real_authority)'
```

It was last run against Pebble 2.10.3.

## With the released programs

`oak-bench` starts the programs next to it and measures them against [`limits.toml`](../crates/oaktree-bench/limits.toml). A limit that is missed fails the run.

```sh
cargo build --release
target/release/oak-bench --help
target/release/oak-bench power-loss far-apart lost-leader
```

| Scenario | What it does | What it needs |
|---|---|---|
| `power-loss` | Cuts the power of a virtual machine twenty times while the server in it is busy, on ext4 and xfs, and looks for every accepted write | `/dev/kvm`, Firecracker, the guest kernel and `mkfs.xfs` |
| `far-apart` | Puts 15 ms and some packet loss between three servers, then cuts each one off in turn | User namespaces and `tc` |
| `lost-leader` | Kills and freezes servers under load | |
| `shards` | Compares 1, 3 and 6 shards on servers that each get half a processor core | A systemd user session |
| `hostile` | Sends thousands of bad requests a second while others work | |
| `soak` | Mixes all of it for an hour | |

## What is not shown

- All of this ran on one machine. Distance and power loss are simulated there, and disks that lie about what they stored are not simulated at all.
- Nobody outside the project has reviewed its security or its cryptography.
- Oak has not yet carried real work.
