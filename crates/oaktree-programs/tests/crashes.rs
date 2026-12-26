use oaktree_testing::{Any, free_address};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

const START: Duration = Duration::from_secs(30);

struct Server {
    binary: PathBuf,
    data: PathBuf,
    listen: String,
    process: Mutex<Option<Child>>,
}

fn server_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_oak-server"))
}

impl Server {
    fn new(dir: &Path) -> Any<Self> {
        let server = Self {
            binary: server_binary(),
            data: dir.join("server"),
            listen: free_address()?.to_string(),
            process: Mutex::new(None),
        };
        server.start()?;
        Ok(server)
    }

    fn start(&self) -> Any<()> {
        let process = Command::new(&self.binary)
            .args(["run", "--development", "--listen", &self.listen, "--data-dir"])
            .arg(&self.data)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        *self.process.lock().map_err(|_| "poisoned")? = Some(process);
        let deadline = Instant::now() + START;
        while std::net::TcpStream::connect(&self.listen).is_err() {
            if Instant::now() > deadline {
                return Err("the server did not start".into());
            }
            sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    fn kill(&self) -> Any<()> {
        if let Some(mut process) = self.process.lock().map_err(|_| "poisoned")?.take() {
            process.kill()?;
            process.wait()?;
        }
        Ok(())
    }

    fn certificate(&self) -> String {
        self.data.join("development-tls/certificate.pem").display().to_string()
    }

    fn url(&self) -> String {
        format!("https://{}", self.listen)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.kill());
    }
}

struct Desk {
    home: PathBuf,
    root: PathBuf,
}

impl Desk {
    fn new(dir: &Path) -> Any<Self> {
        let desk = Self {
            home: dir.join("home"),
            root: dir.join("work"),
        };
        fs::create_dir_all(&desk.root)?;
        Ok(desk)
    }

    fn command(&self, words: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_oak"));
        command
            .args(words)
            .current_dir(&self.root)
            .env("OAK_HOME", &self.home)
            .env("USER", "ana")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, words: &[&str]) -> Any<Output> {
        Ok(self.command(words).output()?)
    }

    fn fine(&self, words: &[&str]) -> Any<String> {
        let output = self.run(words)?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr).into_owned();
            return Err(format!("oak {}: {} {err}", words.join(" "), output.status).into());
        }
        Ok(String::from_utf8(output.stdout)?)
    }

    fn sign_up(&self, server: &Server) -> Any<()> {
        let code = fs::read_to_string(server.data.join("operator.code"))?;
        let trust = server.certificate();
        self.fine(&["register", "ana", &server.url(), "--code", code.trim(), "--trust", &trust])?;
        self.fine(&["init"])?;
        self.fine(&["commit", "-m", "start"])?;
        self.fine(&["connect", &format!("{}/ana/app", server.url()), "--create"])?;
        self.fine(&["land"])?;
        Ok(())
    }

    fn files(&self) -> Any<BTreeMap<String, Vec<u8>>> {
        let mut found = BTreeMap::new();
        let mut folders = vec![self.root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder)? {
                let path = entry?.path();
                if path.file_name().is_some_and(|name| name == ".oak") {
                    continue;
                }
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let name = path.strip_prefix(&self.root)?.display().to_string();
                    found.insert(name, fs::read(&path)?);
                }
            }
        }
        Ok(found)
    }
}

#[test]
fn nothing_acknowledged_is_lost_when_the_server_is_killed() -> Any<()> {
    const ROUNDS: usize = 6;
    let dir = tempfile::tempdir()?;
    let server = Server::new(dir.path())?;
    let desk = Desk::new(dir.path())?;
    desk.sign_up(&server)?;

    let (over, landings) = (AtomicBool::new(false), AtomicUsize::new(0));
    let acknowledged = std::thread::scope(|scope| -> Any<Vec<String>> {
        let worker = scope.spawn(|| -> Any<Vec<String>> {
            let mut acknowledged = Vec::new();
            let mut number = 0;
            while !over.load(Ordering::Relaxed) {
                number += 1;
                let name = format!("piece-{number}");
                fs::write(desk.root.join(&name), &name)?;
                desk.fine(&["commit", "-m", &name])?;
                let landed = desk.run(&["land", "--json"])?;
                let answer: Value = serde_json::from_slice(&landed.stdout)?;
                if answer["ok"] == true {
                    acknowledged.push(name);
                    landings.fetch_add(1, Ordering::Relaxed);
                }
            }
            Ok(acknowledged)
        });
        let mut outcome = Ok(());
        for round in 0..ROUNDS {
            let (before, since) = (landings.load(Ordering::Relaxed), Instant::now());
            while landings.load(Ordering::Relaxed) == before
                && since.elapsed() < START
                && !worker.is_finished()
            {
                sleep(Duration::from_millis(5));
            }
            sleep(Duration::from_millis(97 * round as u64));
            outcome = server.kill().and_then(|()| server.start());
            if outcome.is_err() {
                break;
            }
        }
        sleep(Duration::from_millis(300));
        over.store(true, Ordering::Relaxed);
        let acknowledged = worker.join().map_err(|_| "the worker crashed")??;
        outcome.map(|()| acknowledged)
    })?;
    assert!(acknowledged.len() >= ROUNDS, "only {} landed", acknowledged.len());

    let other = Desk {
        home: desk.home.clone(),
        root: dir.path().join("fresh"),
    };
    let into = other.root.display().to_string();
    desk.fine(&["clone", "ana/app", &into])?;
    for name in &acknowledged {
        assert_eq!(fs::read_to_string(other.root.join(name))?, *name);
    }
    desk.fine(&["sync"])?;
    desk.fine(&["fsck"])?;
    server.kill()?;
    let checked = Command::new(&server.binary)
        .args(["check", "--development", "--data-dir"])
        .arg(&server.data)
        .output()?;
    assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stdout));
    Ok(())
}

#[test]
fn killing_a_switch_never_leaves_a_mixture() -> Any<()> {
    let dir = tempfile::tempdir()?;
    let desk = Desk::new(dir.path())?;
    desk.fine(&["init"])?;
    kill_switches(&desk, &desk.root.join(".oak"), false)
}

#[test]
fn killing_a_switch_or_the_mount_of_a_virtual_checkout_never_leaves_a_mixture() -> Any<()> {
    let dir = tempfile::tempdir()?;
    let server = Server::new(dir.path())?;
    let first = Desk::new(dir.path())?;
    first.sign_up(&server)?;
    let desk = Mounted(Desk {
        home: first.home.clone(),
        root: dir.path().join("lazy"),
    });
    let into = desk.0.root.display().to_string();
    first.fine(&["clone", "ana/app", &into, "--virtual"])?;
    let kept = dir.path().join(".lazy.oak");
    kill_switches(&desk.0, &kept, false)?;
    desk.0.fine(&["land"])?;
    kill_switches(&desk.0, &kept, true)
}

#[test]
fn a_virtual_checkout_comes_back_at_once_after_its_mount_was_killed() -> Any<()> {
    const ROUNDS: usize = 60;
    let dir = tempfile::tempdir()?;
    let server = Server::new(dir.path())?;
    let first = Desk::new(dir.path())?;
    first.sign_up(&server)?;
    let desk = Mounted(Desk {
        home: first.home.clone(),
        root: dir.path().join("lazy"),
    });
    let into = desk.0.root.display().to_string();
    first.fine(&["clone", "ana/app", &into, "--virtual"])?;
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let _may_be_gone = fs::read_dir(&desk.0.root).map(Iterator::count);
                }
            });
        }
        let done = (0..ROUNDS).try_for_each(|round| -> Any<()> {
            if round == ROUNDS / 2 {
                stop.store(true, Ordering::Relaxed);
            }
            let _is_now_remembered = fs::metadata(&desk.0.root)?;
            kill_mount(&desk.0.root)?;
            let mounted = desk.0.command(&["mount", &into]).current_dir("/").output()?;
            let said = String::from_utf8_lossy(&mounted.stderr);
            assert!(mounted.status.success(), "round {round}: {said}");
            Ok(())
        });
        stop.store(true, Ordering::Relaxed);
        done
    })?;

    let mut inside = Command::new("sh")
        .args(["-c", "cd \"$1\" && echo in && read -r go && exec \"$0\" mount", env!("CARGO_BIN_EXE_oak"), &into])
        .env("OAK_HOME", &desk.0.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut said = [0; 3];
    inside.stdout.as_mut().ok_or("no output")?.read_exact(&mut said)?;
    kill_mount(&desk.0.root)?;
    inside.stdin.take().ok_or("no input")?.write_all(b"go\n")?;
    let mounted = inside.wait_with_output()?;
    let said = String::from_utf8_lossy(&mounted.stderr);
    assert!(mounted.status.success(), "from inside: {said}");
    desk.0.fine(&["status"])?;
    Ok(())
}

struct Nothing;

impl fuser::Filesystem for Nothing {}

#[test]
fn a_dead_mount_of_another_program_is_left_alone() -> Any<()> {
    let dir = tempfile::tempdir()?;
    let drive = dir.path().canonicalize()?.join("drive");
    fs::create_dir(&drive)?;
    let desk = Desk::new(dir.path())?;
    let mut config = fuser::Config::default();
    config.mount_options = vec![fuser::MountOption::FSName("drive".to_string())];
    let _unmounts = Mounted(Desk {
        home: desk.home.clone(),
        root: drive.clone(),
    });
    let _held = fuser::spawn_mount(Nothing, &drive, &config)?;
    let number = || -> Any<Option<String>> {
        let mounts = fs::read_to_string("/proc/self/mountinfo")?;
        let place = drive.display().to_string();
        let line = mounts.lines().find(|line| line.split(' ').nth(4) == Some(&place));
        let device = line.and_then(|line| line.split(' ').nth(2));
        Ok(device.and_then(|device| device.split(':').nth(1)).map(str::to_string))
    };
    let before = number()?.ok_or("the drive is not mounted")?;
    fs::write(format!("/sys/fs/fuse/connections/{before}/abort"), "1")?;

    let into = drive.join("app").display().to_string();
    let answer = desk.command(&["mount", &into]).current_dir("/").output()?;
    assert!(!answer.status.success());
    assert_eq!(number()?, Some(before));
    Ok(())
}

struct Mounted(Desk);

impl Drop for Mounted {
    fn drop(&mut self) {
        let _done = Command::new("fusermount3").args(["-uz", "--"]).arg(&self.0.root).output();
    }
}

fn kill_mount(root: &Path) -> Any<()> {
    for entry in fs::read_dir("/proc")? {
        let place = entry?.path();
        let words = fs::read(place.join("cmdline")).unwrap_or_default();
        let words: Vec<&[u8]> = words.split(|byte| *byte == 0).collect();
        if words.contains(&"--foreground".as_bytes())
            && words.contains(&root.as_os_str().as_encoded_bytes())
        {
            let process = place.file_name().ok_or("no process")?.to_os_string();
            Command::new("kill").arg("-9").arg(process).status()?;
        }
    }
    Ok(())
}

fn kill_switches(desk: &Desk, kept: &Path, with_mount: bool) -> Any<()> {
    const FILES: usize = 1500;
    const ROUNDS: u64 = 14;
    let (main_name, side_name) = if with_mount { ("main", "again") } else { ("main", "side") };
    let fill = |text: &str| -> Any<()> {
        for number in 0..FILES {
            let folder = desk.root.join(format!("d{}", number % 30));
            fs::create_dir_all(&folder)?;
            fs::write(folder.join(format!("f{number}")), format!("{text} {number}\n"))?;
        }
        Ok(())
    };
    fill("main")?;
    desk.fine(&["commit", "-m", "main", "--allow-empty"])?;
    let main = desk.files()?;
    desk.fine(&["switch", "-c", side_name])?;
    fill(side_name)?;
    fs::write(desk.root.join("extra"), "only here\n")?;
    fs::remove_dir_all(desk.root.join("d3"))?;
    fs::write(desk.root.join("d3"), "a file now\n")?;
    desk.fine(&["commit", "-m", "side"])?;
    let side = desk.files()?;
    let journal = kept.join("journal.json");
    desk.fine(&["switch", main_name])?;

    let mut interrupted = 0;
    for round in 0..ROUNDS {
        let to = if round % 2 == 0 { side_name } else { main_name };
        let mut child = desk.command(&["switch", to]).spawn()?;
        while !journal.exists() && child.try_wait()?.is_none() {
            sleep(Duration::from_micros(200));
        }
        sleep(Duration::from_millis(3 * round));
        if with_mount {
            kill_mount(&desk.root)?;
        } else {
            child.kill()?;
        }
        if !child.wait()?.success() {
            interrupted += 1;
        }
        if with_mount {
            let mut again = desk.command(&["mount", &desk.root.display().to_string()]);
            let mounted = again.current_dir("/").output()?;
            assert!(mounted.status.success(), "{}", String::from_utf8_lossy(&mounted.stderr));
        }
        let status = desk.fine(&["status"])?;
        assert!(status.contains("nothing to commit"), "{status}");
        let now = desk.files()?;
        let expected = if status.contains(&format!("on {side_name}")) { &side } else { &main };
        assert!(now == *expected, "round {round} left a mixture");
        desk.fine(&["switch", to])?;
        assert!(desk.files()? == if to == side_name { side.clone() } else { main.clone() });
    }
    assert!(interrupted >= 4, "only {interrupted} were interrupted");
    desk.fine(&["fsck"])?;
    Ok(())
}

fn bytes_in(folder: &Path) -> Any<u64> {
    let mut total = 0;
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            } else {
                total += entry.metadata()?.len();
            }
        }
    }
    Ok(total)
}

fn noise(length: u64, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect()
}

#[test]
fn a_cache_on_this_machine_fills_up_and_is_not_needed() -> Any<()> {
    const SIZE: u64 = 3_000_000;
    let dir = tempfile::tempdir()?;
    let server = Server::new(dir.path())?;
    let desk = Desk::new(dir.path())?;
    desk.sign_up(&server)?;
    let contents = noise(SIZE, 7);
    fs::write(desk.root.join("large"), &contents)?;
    desk.fine(&["commit", "-m", "large"])?;
    desk.fine(&["land"])?;

    let socket = dir.path().join("cache.sock");
    let held = dir.path().join("cache");
    let mut cache = Command::new(&server.binary)
        .args(["cache", "--upstream", &server.url(), "--trust", &server.certificate()])
        .arg("--data-dir")
        .arg(&held)
        .arg("--socket")
        .arg(&socket)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + START;
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        if Instant::now() > deadline {
            cache.kill()?;
            return Err("the cache did not start".into());
        }
        sleep(Duration::from_millis(20));
    }
    let outcome = (|| -> Any<()> {
        desk.fine(&["cache", &format!("unix:{}", socket.display())])?;
        for name in ["first", "second"] {
            let into = dir.path().join(name);
            desk.fine(&["clone", "ana/app", &into.display().to_string()])?;
            assert_eq!(fs::read(into.join("large"))?, contents);
            let kept = bytes_in(&held)?;
            assert!(kept > SIZE && kept < SIZE * 2, "{kept} bytes in the cache");
        }
        Ok(())
    })();
    cache.kill()?;
    cache.wait()?;
    outcome?;
    let into = dir.path().join("third");
    desk.fine(&["clone", "ana/app", &into.display().to_string()])?;
    assert_eq!(fs::read(into.join("large"))?, contents);
    Ok(())
}

#[test]
fn commands_at_the_same_time_wait_for_each_other() -> Any<()> {
    const WORKERS: usize = 8;
    let dir = tempfile::tempdir()?;
    let desk = Desk::new(dir.path())?;
    desk.fine(&["init"])?;
    desk.fine(&["commit", "-m", "start"])?;
    std::thread::scope(|scope| -> Any<()> {
        let mut workers = Vec::new();
        for worker in 0..WORKERS {
            let desk = &desk;
            workers.push(scope.spawn(move || -> Any<()> {
                let name = format!("by-{worker}");
                fs::write(desk.root.join(&name), &name)?;
                desk.fine(&["commit", "-m", &name, &name])?;
                Ok(())
            }));
        }
        for worker in workers {
            worker.join().map_err(|_| "a worker crashed")??;
        }
        Ok(())
    })?;
    let log: Value = serde_json::from_str(&desk.fine(&["log", "--json"])?)?;
    assert_eq!(log["result"].as_array().map(Vec::len), Some(WORKERS + 1));
    assert!(desk.fine(&["status"])?.contains("nothing to commit"));
    Ok(())
}

#[test]
fn damage_is_found_and_said() -> Any<()> {
    let dir = tempfile::tempdir()?;
    let desk = Desk::new(dir.path())?;
    fs::write(desk.root.join("noise"), noise(200_000, 3))?;
    desk.fine(&["init"])?;
    desk.fine(&["commit", "-m", "start"])?;
    let packs = desk.root.join(".oak/cas");
    let pack = fs::read_dir(&packs)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.extension().is_some_and(|kind| kind == "oakpack"))
        .ok_or("no pack")?;
    let mut bytes = fs::read(&pack)?;
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x10;
    fs::write(&pack, bytes)?;
    let checked = desk.run(&["fsck", "--json"])?;
    assert_eq!(checked.status.code(), Some(1), "{}", String::from_utf8_lossy(&checked.stdout));
    let answer: Value = serde_json::from_slice(&checked.stdout)?;
    assert_eq!(answer["ok"], false);
    Ok(())
}
