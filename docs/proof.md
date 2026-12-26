# How Oak is tested

In each repository, `cargo nextest run --workspace` runs everything that needs only this machine. [`audit.json`](../audit.json) and [`parity.json`](../parity.json) say which test shows which promise, and a test checks that those names exist.

Some proof needs more than that. This page says what, and how to run it.

## On a disk that forgets

A disk may keep any part of what it was given until a program asks it to sync, and lose the rest when the power goes. The tests bring [such a disk](https://github.com/oaktree-scm/server/blob/main/crates/oaktree-testing/src/disk.rs). It remembers which writes and names were synced. When its power is cut it keeps those, and a random part of the rest, down to single sectors. It can also fail to sync or be full.

- [`stores.rs`](https://github.com/oaktree-scm/server/blob/main/crates/oaktree-testing/tests/stores.rs) runs the object store, the records and the log of a shard on it. Six threads write while the disk fails, fills up or loses power, or the program is killed. After each of 60 rounds, what was confirmed must still be there.
- [`workspaces.rs`](https://github.com/oaktree-scm/server/blob/main/crates/oaktree-testing/tests/workspaces.rs) cuts `oak` off in the middle of commits, switches, merges, stashes, undos and more. The next command must find everything as before or as after, and `status` must tell the truth about every file.
- [`disks.rs`](https://github.com/oaktree-scm/server/blob/main/crates/oaktree-server/tests/disks.rs) does the same with whole servers, alone and three in a cluster.

Each run picks a new seed and prints it. `OAK_TEST_SEED` repeats the choices of a run, though not its exact timing.

## Against a simple model

[`model.rs`](https://github.com/oaktree-scm/server/blob/main/crates/oaktree-server/tests/model.rs) lets five people do 1,500 random things over HTTP: change files, land late, revert, branch, write issues, change who may do what, and rename, hide, archive, delete and bring back repositories. In between, the server restarts, cleans up with no waiting time, or is replaced by its own restored backup. A plain model in memory says what each answer must be, including who must be refused. Ten times during a run, every file, history, branch and issue must match it. The same work also goes through three nodes of a cluster while nodes leave and come back, and ends by restoring a backup of that cluster.

[`folders.rs`](../crates/oaktree-programs/tests/walkthrough/folders.rs) does this for the `oak` command. Three people, one of them with files loaded on demand, change, rename and remove files with awkward names, links, programs, empty files and large binary files. They commit, sync, land and resolve conflicts. After each command, every byte in their folder must be what the model says, and in the end all folders must be the same.

Merging is checked for every combination: each mix of a file, another version, a link, a program, a folder and nothing at all on both sides, also after two earlier merges that disagreed. Either both changes are kept whole, or Oak asks.

## With real jobs

[`tests/runner`](../crates/oaktree-programs/tests/runner) starts a server and a runner, lands changes, and looks at what the jobs did: what they could see and reach, what stopped them, what the merge queue made of them, and what happens when the runner stops or crashes. Code from a stranger runs in a virtual machine.

These tests need `/dev/kvm`, Firecracker, bubblewrap, FUSE and a systemd user session. They also need a guest kernel at `target/guest/vmlinux`, or named in `OAK_GUEST_KERNEL`; [the operator guide](https://github.com/oaktree-scm/server/blob/main/crates/oaktree-server/guide/runners.md) says which one. CI has none of this and leaves them out, so run them by hand:

```sh
cargo nextest run -p oaktree-programs -E 'binary(runner)'
```

How a runner starts, refuses unsafe settings and cleans up after a crash needs no server. Those tests are in the [runner](https://github.com/oaktree-scm/runner) repository.

## Against a real S3 server

The ordinary tests use a small stand-in for S3. To use a real server, make a bucket called `contents` that the key `oak-test-key` with the secret `not a real secret` may use, and name the server, in the [server](https://github.com/oaktree-scm/server) repository:

```sh
OAK_TEST_BUCKET=http://127.0.0.1:8333 \
  cargo nextest run -p oaktree-server --run-ignored only -E 'test(real_bucket)'
```

One test stores contents in the bucket, reads them back after the server lost its own copy, and removes only what is unused. The other backs a cluster up into the bucket and restores it from there. They were last run against SeaweedFS 4.52.

## Against a real certificate authority

[Pebble](https://github.com/letsencrypt/pebble) is the authority that Let's Encrypt gives out for testing. The test starts it, gets a certificate from it, and keeps asking the server for more than one certificate lifetime while it is renewed. This one is in the server repository too:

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
| `peak` | Lands and reads as fast as the machine can, and counts the processor instructions of one landing and one read | `perf` |
| `crowded` | Fills one repository with 40,000 landings, reviews, issues and branches and compares it with an empty one | |
| `shards` | Compares 1, 3 and 6 shards on servers that each get half a processor core | A systemd user session |
| `hostile` | Sends thousands of bad requests a second while others work | |
| `thrash` | Lands, reads and writes issues in 300 repositories as fast as the machine can until every store has outgrown its cache, then as much again, or until the first failure; checks every answer, kills all servers at once, and checks that a step costs the same and memory no longer grows | `perf` |
| `soak` | Kills, freezes, stops and damages each of three servers once, in a random order, while others write; one server gets its share last, and until then its memory may not keep growing | |

## What is not shown

- All of this ran on one machine. Distance and power loss are simulated there, and disks that say a sync worked when it did not are not simulated at all.
- Nobody outside the project has reviewed its security or its cryptography.
- Oak has not yet carried real work.
