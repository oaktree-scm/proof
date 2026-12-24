use crate::report::Findings;
use crate::world::{Programs, dice};
use oaktree_client::Identity;
use oaktree_crypto::HybridKeypair;
use oaktree_guest::loopback::start_loopback;
use oaktree_testing::processes::Process;
use oaktree_testing::{Any, Bench, Person};
use rustix::mount::{MountFlags, mount};
use rustix::system::{RebootCommand, reboot};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

const CUTS: usize = 10;
const WRITERS: usize = 8;
const READS_AT_ONCE: usize = 16;
const DISK_BYTES: u64 = 3 << 30;
const SECTOR: usize = 512;
const LONGEST_START: Duration = Duration::from_secs(60);
const LONGEST_CHECK: Duration = Duration::from_secs(120);
const SAID: &str = "oak-power ";
const OWN_DIR: &str = "/data/oak";
const AUTHORITIES: &str = "etc/ssl/certs/ca-certificates.crt";
const KEY: &str = "/data/ana.key";
const FILE_SYSTEMS: [(&str, &[&str]); 2] = [
    ("ext4", &["-q", "-F"]),
    (
        "xfs",
        &["-q", "-f", "-m", "bigtime=0,inobtcount=0,rmapbt=0", "-i", "nrext64=0,exchange=0", "-n", "parent=0"],
    ),
];

fn say(what: &str) {
    println!("{SAID}{what}");
}

fn run(program: &str, words: &[&str], last: &Path) -> Any<()> {
    let output = Command::new(program).args(words).arg(last).output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("{program}: {}", String::from_utf8_lossy(&output.stderr)).into())
    }
}

fn libraries(program: &Path) -> Any<Vec<PathBuf>> {
    let output = Command::new("ldd").arg(program).output()?;
    let text = String::from_utf8(output.stdout)?;
    let found = |line: &str| line.split_whitespace().find(|word| word.starts_with('/')).map(PathBuf::from);
    Ok(text.lines().filter_map(found).collect())
}

fn programs_disk(programs: &Programs, dir: &Path) -> Any<PathBuf> {
    let tree = dir.join("tree");
    for name in ["dev", "proc", "run", "data", "lib64", "usr/lib", "etc/ssl/certs"] {
        fs::create_dir_all(tree.join(name))?;
    }
    fs::copy(Path::new("/").join(AUTHORITIES), tree.join(AUTHORITIES))?;
    let own = std::env::current_exe()?;
    fs::copy(&own, tree.join("oak-bench"))?;
    fs::copy(&programs.server, tree.join("oak-server"))?;
    for library in libraries(&own)?.into_iter().chain(libraries(&programs.server)?) {
        let name = library.file_name().ok_or("a library without a name")?;
        for place in ["lib64", "usr/lib"] {
            fs::copy(&library, tree.join(place).join(name))?;
        }
    }
    let disk = dir.join("programs");
    File::create(&disk)?.set_len(1 << 30)?;
    let from = tree.display().to_string();
    run("mkfs.ext4", &["-q", "-F", "-d", &from], &disk)?;
    Ok(disk)
}

struct Machine {
    process: Child,
    lines: Receiver<String>,
}

struct Round<'a> {
    kind: &'a str,
    number: usize,
    is_last: bool,
}

struct Room<'a> {
    kernel: &'a Path,
    programs: PathBuf,
    dir: PathBuf,
}

impl Room<'_> {
    fn start(&self, disk: &Path, accepted: &BTreeSet<String>, round: &Round<'_>) -> Any<Machine> {
        let mut list = accepted.iter().map(|line| format!("{line}\n")).collect::<String>().into_bytes();
        list.resize((list.len() + 1).next_multiple_of(SECTOR), 0);
        let accepted = self.dir.join("accepted");
        fs::write(&accepted, list)?;
        let boot = format!(
            "console=ttyS0 reboot=k panic=1 quiet loglevel=3 root=/dev/vda ro init=/oak-bench \
             OAK_KIND={} OAK_ROUND={} OAK_LAST={}",
            round.kind, round.number, round.is_last
        );
        let drive = |id: &str, path: &Path, is_root: bool| {
            json!({
                "drive_id": id, "path_on_host": path, "is_root_device": false,
                "is_read_only": is_root, "cache_type": "Writeback",
            })
        };
        let settings = json!({
            "boot-source": { "kernel_image_path": self.kernel, "boot_args": boot },
            "drives": [
                drive("programs", &self.programs, true),
                drive("data", disk, false),
                drive("accepted", &accepted, true),
            ],
            "machine-config": { "vcpu_count": 4, "mem_size_mib": 3072 },
            "entropy": {},
        });
        let file = self.dir.join("machine.json");
        fs::write(&file, settings.to_string())?;
        let mut process = Command::new("firecracker")
            .args(["--no-api", "--level", "Error", "--config-file"])
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = process.stdout.take().ok_or("no console")?;
        let (told, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).trim().to_string();
                if told.send(line).is_err() {
                    return;
                }
            }
        });
        Ok(Machine { process, lines })
    }
}

impl Machine {
    fn cut_power(&mut self) -> Any<()> {
        self.process.kill()?;
        self.process.wait()?;
        Ok(())
    }

    fn until(&self, word: &str, patience: Duration, mut other: impl FnMut(&str)) -> Any<String> {
        let deadline = Instant::now() + patience;
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    return Err(format!("the machine never said '{word}': {}", seen.join("\n")).into());
                }
            };
            match line.strip_prefix(SAID) {
                Some(said) if said.starts_with("failed ") => {
                    return Err(format!("inside the machine: {said}").into());
                }
                Some(said) => match said.strip_prefix(word) {
                    Some(rest) => return Ok(rest.trim().to_string()),
                    None => other(said),
                },
                None => seen.push(line),
            }
            if seen.len() > 40 {
                seen.remove(0);
            }
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        drop(self.cut_power());
    }
}

pub fn power_loss(programs: &Programs, kernel: &Path) -> Any<Findings> {
    let place = tempfile::tempdir()?;
    let room = Room {
        kernel,
        programs: programs_disk(programs, place.path())?,
        dir: place.path().to_path_buf(),
    };
    let mut found = Findings::default();
    let (mut lost, mut damaged, mut slowest) = (0, 0, Duration::ZERO);
    for (kind, options) in FILE_SYSTEMS {
        let disk = place.path().join(kind);
        File::create(&disk)?.set_len(DISK_BYTES)?;
        run(&format!("mkfs.{kind}"), options, &disk)?;
        let mut accepted = BTreeSet::new();
        for number in 0..=CUTS {
            let round = Round {
                kind,
                number,
                is_last: number == CUTS,
            };
            let started = Instant::now();
            let mut machine = room.start(&disk, &accepted, &round)?;
            machine.until("ready", LONGEST_START, |_| {})?;
            slowest = slowest.max(started.elapsed());
            let mut complaints = Vec::new();
            let gone = machine.until("gone", LONGEST_CHECK, |line| complaints.push(line.to_string()))?;
            lost += gone.parse::<usize>()?;
            complaints.into_iter().take(3).for_each(|complaint| found.note(complaint));
            if round.is_last {
                let state = machine.until("state", LONGEST_CHECK, |_| {})?;
                damaged += usize::from(!state.ends_with("objects are intact"));
                found.note(format!(
                    "{kind}: the power was cut {CUTS} times while {WRITERS} writers worked; all {} \
                     accepted writes were looked for after each cut; at the end {state}",
                    accepted.len()
                ));
                continue;
            }
            let busy = Duration::from_millis(1000 + u64::try_from(dice())? % 9000);
            std::thread::sleep(busy);
            machine.cut_power()?;
            for line in machine.lines.iter() {
                if let Some(write) = line.strip_prefix(SAID).and_then(|said| said.strip_prefix("wrote ")) {
                    accepted.insert(write.to_string());
                }
            }
        }
        if accepted.len() < CUTS * WRITERS {
            return Err(format!("only {} writes were accepted on {kind}", accepted.len()).into());
        }
    }
    found.set("lost", lost as f64);
    found.set("damaged", damaged as f64);
    found.set("came_back_s", slowest.as_secs_f64());
    found.note(
        "the server runs in a virtual machine whose memory is thrown away without warning, so that \
         only what it had sent to its disk is left; a write counts once the server has said yes. \
         The disk itself keeps its power, so this says nothing about disks that lose what they \
         promised to keep",
    );
    Ok(found)
}

fn setting(name: &str) -> Any<String> {
    std::env::var(name).map_err(|_| format!("{name} is not set").into())
}

fn prepare() -> Any<()> {
    let plain = MountFlags::NOSUID;
    let _ = mount("dev", "/dev", "devtmpfs", plain, None);
    mount("proc", "/proc", "proc", plain, None)?;
    mount("run", "/run", "tmpfs", plain, None)?;
    mount("/dev/vdb", "/data", setting("OAK_KIND")?.as_str(), plain, None)?;
    fs::create_dir_all(OWN_DIR)?;
    Ok(start_loopback()?)
}

fn accepted_before() -> Any<Vec<String>> {
    let mut raw = Vec::new();
    File::open("/dev/vdc")?.read_to_end(&mut raw)?;
    let text = raw.split(|byte| *byte == 0).next().unwrap_or_default();
    Ok(String::from_utf8(text.to_vec())?.lines().map(str::to_string).collect())
}

async fn ana(node: &Process) -> Any<Person> {
    if !Path::new(KEY).exists() {
        let key = HybridKeypair::generate()?;
        let mut file = File::create(KEY)?;
        file.write_all(key.to_hex().as_bytes())?;
        file.sync_all()?;
        File::open("/data")?.sync_all()?;
    }
    let key = Arc::new(HybridKeypair::from_hex(&fs::read_to_string(KEY)?)?);
    let input = json!({ "account": "ana", "public_key": key.public_key(), "code": null });
    drop(node.client(Identity::Nobody)?.ask::<Value>("account.register", input).await);
    node.person("ana", &key)
}

async fn is_there(who: &Person, write: &str) -> bool {
    let words: Vec<&str> = write.split(' ').collect();
    let (operation, input, field, wanted) = match words.as_slice() {
        ["issue", repo, number, title] => (
            "issue.get",
            json!({ "org": "ana", "repo": repo, "number": number.parse::<u64>().unwrap_or(0) }),
            "title",
            *title,
        ),
        ["file", repo, path] => (
            "file.read",
            json!({ "org": "ana", "repo": repo, "revision": "main", "path": path }),
            "text",
            *path,
        ),
        _ => return false,
    };
    who.ask(operation, input).await.is_ok_and(|found| found[field] == json!(wanted))
}

async fn count_gone(who: &Arc<Person>, writes: Vec<String>) -> Any<usize> {
    let mut gone = 0;
    let mut looking = JoinSet::new();
    let shares = writes.len().div_ceil(READS_AT_ONCE).max(1);
    for share in writes.chunks(shares) {
        let (who, share) = (Arc::clone(who), share.to_vec());
        looking.spawn(async move {
            let mut missing = 0;
            for write in share {
                if !is_there(&who, &write).await {
                    say(&format!("lost {write}"));
                    missing += 1;
                }
            }
            missing
        });
    }
    while let Some(missing) = looking.join_next().await {
        gone += missing?;
    }
    Ok(gone)
}

async fn write_forever(who: Arc<Person>, repo: String) -> Any<()> {
    let bench = Bench::default();
    let place = json!({ "org": "ana", "name": repo });
    who.ask("repo.create", place).await?;
    let mut tip = None;
    for count in 0usize.. {
        let title = format!("issue{count}");
        let input = json!({ "org": "ana", "repo": repo, "title": title });
        let made = who.ask("issue.create", input).await?;
        say(&format!("wrote issue {repo} {} {title}", made["number"]));
        let path = format!("d{}/f{count}", count % 20);
        let files: [(&str, Option<&[u8]>); 1] = [(&path, Some(path.as_bytes()))];
        let change = bench.change("ana", &who.key, tip, &files, "Add")?;
        tip = Some(who.land("ana", &repo, change).await?);
        say(&format!("wrote file {repo} {path}"));
    }
    Ok(())
}

async fn live() -> Any<()> {
    prepare()?;
    let node = Process::alone(Path::new("/oak-server"), Path::new(OWN_DIR))?;
    node.start()?;
    node.is_ready().await?;
    let who = Arc::new(ana(&node).await?);
    who.ask("account.show", json!({})).await?;
    say("ready");
    let gone = count_gone(&who, accepted_before()?).await?;
    say(&format!("gone {gone}"));
    if setting("OAK_LAST")? == "true" {
        node.finish(Duration::from_secs(30))?;
        let checked = node.output(&["check"])?;
        let text = String::from_utf8(checked.stdout)?;
        say(&format!("state {}", text.lines().last().unwrap_or("nothing was said")));
        return Ok(());
    }
    let round = setting("OAK_ROUND")?;
    let mut writing = JoinSet::new();
    for number in 0..WRITERS {
        writing.spawn(write_forever(Arc::clone(&who), format!("w{round}x{number}")));
    }
    while let Some(ended) = writing.join_next().await {
        ended??;
    }
    Ok(())
}

pub async fn inside() -> ! {
    if let Err(error) = live().await {
        say(&format!("failed {error}"));
        println!("{}", fs::read_to_string(format!("{OWN_DIR}/log")).unwrap_or_default());
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let _ = reboot(RebootCommand::Restart);
    std::process::exit(1)
}
