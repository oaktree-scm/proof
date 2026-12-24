use crate::load::{Lane, at_rate};
use crate::machine::{Watch, memory_mb};
use crate::report::Findings;
use crate::world::{Programs, World, dice};
use oaktree_client::{Call, Client, Identity};
use oaktree_testing::processes::{Processes, Shape, Signal};
use oaktree_testing::scrape::measures;
use oaktree_testing::workload::{Gaps, Writer, Written};
use oaktree_testing::{Any, Person};
use serde_json::json;
use std::fs;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;

pub const NODES: usize = 3;

pub struct Writing {
    stop: Arc<AtomicBool>,
    working: Vec<JoinHandle<Any<(Writer, Written, Gaps)>>>,
}

pub struct Kept {
    pub accepted: usize,
    pub lost: usize,
    pub longest: Duration,
    pub complaints: Vec<String>,
}

impl Writing {
    pub async fn start(world: &World, writers: usize, pause: Duration) -> Any<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let mut working = Vec::new();
        for number in 0..writers {
            let person = &world.people[number % world.people.len()];
            let repo = format!("w{number}");
            person.ask("repo.create", json!({ "org": person.name, "name": repo })).await?;
            let mut people = world.servers.everywhere(person)?;
            people.rotate_left(number % NODES);
            let writer = Writer {
                org: person.name.clone(),
                repo,
                people,
                pause,
            };
            let stop = Arc::clone(&stop);
            working.push(tokio::spawn(async move {
                let gaps = Gaps::default();
                let written = writer.write(&stop, &gaps).await?;
                Ok((writer, written, gaps))
            }));
        }
        Ok(Self { stop, working })
    }

    pub async fn finish(self, world: &World) -> Any<Kept> {
        self.stop.store(true, Ordering::Relaxed);
        let mut kept = Kept {
            accepted: 0,
            lost: 0,
            longest: Duration::ZERO,
            complaints: Vec::new(),
        };
        for work in self.working {
            let (writer, written, gaps) = work.await??;
            kept.accepted += written.total();
            kept.longest = kept.longest.max(gaps.longest());
            let person = writer.people.first().ok_or("nobody wrote")?;
            for who in world.servers.everywhere(person)? {
                if let Err(error) = writer.check(&who, &written).await {
                    kept.lost += 1;
                    kept.complaints.push(error.to_string());
                }
            }
        }
        kept.complaints.truncate(5);
        Ok(kept)
    }
}

async fn restart(servers: &Processes, number: usize, away: Duration) -> Any<()> {
    let node = &servers.nodes[number];
    node.kill()?;
    tokio::time::sleep(away).await;
    node.start()?;
    node.is_ready().await
}

pub async fn lost_leader(programs: &Programs, seconds: usize) -> Any<Findings> {
    let shape = Shape {
        nodes: NODES,
        shards: 16,
        settings: "",
        ..Shape::default()
    };
    let world = World::open(programs, &shape, 4).await?;
    let writing = Writing::start(&world, 24, Duration::from_millis(20)).await?;
    let until = Instant::now() + Duration::from_secs(u64::try_from(seconds)?);
    let mut kills = 0;
    while Instant::now() < until || kills < NODES {
        tokio::time::sleep(Duration::from_secs(6)).await;
        restart(&world.servers, kills % NODES, Duration::from_secs(3)).await?;
        kills += 1;
    }
    let kept = writing.finish(&world).await?;
    let mut found = Findings::default();
    found.set("longest_wait_s", kept.longest.as_secs_f64());
    found.set("lost", kept.lost as f64);
    found.note(format!(
        "{kills} times a server was killed without warning while 24 writers worked; \
         {} accepted writes were read back from all {NODES} servers",
        kept.accepted
    ));
    kept.complaints.into_iter().for_each(|complaint| found.note(complaint));
    Ok(found)
}

struct Intruder {
    client: Client,
    kind: usize,
    let_in: Arc<AtomicUsize>,
}

impl Lane for Intruder {
    async fn step(&mut self) -> Any<()> {
        self.kind += 1;
        let guess = format!("{:032x}{:032x}", dice(), dice());
        let from = format!("10.{}.{}.{}", dice() % 256, dice() % 256, dice() % 256);
        let path = "/v1/repos/person0/repo0/changes/land";
        let mut call = match self.kind % 4 {
            0 => Call::get("/v1/repos/person0/repo0"),
            1 => Call::post(path, "application/json", vec![b'['; 200_000]),
            2 => Call::post(path, "application/json", &b"{\"changes\":\"everything\"}"[..]),
            _ => Call::post("/v1/accounts", "application/json", &b"{\"account\":\"../root\"}"[..]),
        };
        call.headers.push(("authorization", format!("Bearer {guess}")));
        call.headers.push(("x-forwarded-for", from));
        call.signed_in = false;
        if self.client.send_as_is(&call).await.is_ok() {
            self.let_in.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

pub async fn hostile(programs: &Programs, seconds: usize) -> Any<Findings> {
    let shape = Shape {
        nodes: NODES,
        shards: 16,
        settings: "trusted_proxies = [\"127.0.0.1\"]\n",
        ..Shape::default()
    };
    let world = World::open(programs, &shape, 10).await?;
    let (repos, good, bad) = (50, 100.0, 3000.0);
    let steps = seconds * good as usize / repos;
    let lanes = world.landings(repos, steps).await?;
    let let_in = Arc::new(AtomicUsize::new(0));
    let intruders = (0..300)
        .map(|number| {
            Ok(Intruder {
                client: world.servers.nodes[number % NODES].client(Identity::Nobody)?,
                kind: number,
                let_in: Arc::clone(&let_in),
            })
        })
        .collect::<Any<Vec<_>>>()?;
    let flood = tokio::spawn(at_rate(intruders, bad, seconds * bad as usize / 300));
    let watch = Watch::start();
    let mut done = at_rate(lanes, good, steps).await?;
    let usage = watch.stop();
    let flood = flood.await??;
    let mut found = Findings::default();
    found.set("p99_ms", done.at_ms(0.99));
    found.set("failed", done.failed as f64);
    found.set("let_in", let_in.load(Ordering::Relaxed) as f64);
    found.note(format!(
        "{} good landings among {} requests with made-up tokens, broken bodies and changing \
         addresses, {:.0} of them a second",
        done.done(),
        flood.done(),
        flood.per_second()
    ));
    found.errors(&done);
    found.used(&usage);
    Ok(found)
}

fn packs(dir: &Path) -> Any<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(packs(&path)?);
        } else if path.extension().is_some_and(|kind| kind == "oakpack") {
            found.push(path);
        }
    }
    Ok(found)
}

fn damage(dir: &Path) -> Any<()> {
    let packs = packs(dir)?;
    let pack = packs.get(dice() % packs.len().max(1)).ok_or("there is nothing to damage")?;
    let file = fs::OpenOptions::new().read(true).write(true).open(pack)?;
    let size = file.metadata()?.len();
    let place = size / 4 + u64::try_from(dice())? % (size / 2).max(1);
    let mut byte = [0u8; 1];
    file.read_exact_at(&mut byte, place)?;
    file.write_all_at(&[!byte[0]], place)?;
    Ok(())
}

struct Look<'a> {
    who: &'a Person,
    repo: &'a str,
}

impl Look<'_> {
    async fn around(&self) -> usize {
        let place = json!({ "org": self.who.name, "repo": self.repo });
        let at_tip = json!({ "org": self.who.name, "repo": self.repo, "revision": "main" });
        let search = json!({
            "org": self.who.name, "repo": self.repo, "revision": "main", "query": "f1",
        });
        let asked = [("issue.list", place), ("change.log", at_tip), ("code.search", search)];
        let mut failed = 0;
        for (name, input) in asked {
            let answer = tokio::time::timeout(Duration::from_secs(10), self.who.ask(name, input));
            failed += usize::from(!matches!(answer.await, Ok(Ok(_))));
        }
        failed
    }
}

pub async fn soak(programs: &Programs, minutes: usize) -> Any<Findings> {
    const STEADY: usize = 2;
    let shape = Shape {
        nodes: NODES,
        shards: 16,
        settings: "",
        ..Shape::default()
    };
    let world = World::open(programs, &shape, 6).await?;
    let writing = Writing::start(&world, 24, Duration::from_millis(100)).await?;
    let steady = &world.servers.nodes[STEADY];
    let process = steady.id().ok_or("a server is not running")?;
    let (started, whole) = (Instant::now(), Duration::from_secs(60 * u64::try_from(minutes)?));
    let (mut early, mut reads, mut failed) = (None, 0, 0);
    let mut faults = [0usize; 4];
    while started.elapsed() < whole {
        for (number, person) in world.people.iter().enumerate() {
            let repo = format!("w{number}");
            failed += Look { who: person, repo: &repo }.around().await;
            reads += 3;
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
        if early.is_none() && started.elapsed() > whole / 6 {
            early = Some(memory_mb(process));
        }
        let untried = faults.iter().position(|times| *times == 0);
        let kind = untried.unwrap_or_else(|| dice() % faults.len());
        let number = dice() % STEADY;
        faults[kind] += 1;
        match kind {
            0 => restart(&world.servers, number, Duration::from_secs(5)).await?,
            1 => {
                world.servers.nodes[number].signal(Signal::STOP)?;
                tokio::time::sleep(Duration::from_secs(6)).await;
                world.servers.nodes[number].signal(Signal::CONT)?;
            }
            2 => damage(&world.servers.nodes[dice() % NODES].dir)?,
            _ => {
                world.servers.nodes[number].signal(Signal::TERM)?;
                tokio::time::sleep(Duration::from_secs(8)).await;
                restart(&world.servers, number, Duration::ZERO).await?;
            }
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
    let late = memory_mb(process);
    let kept = writing.finish(&world).await?;
    tokio::time::sleep(Duration::from_secs(150)).await;
    let (mut damaged, mut healed, mut checked) = (0.0, 0.0, 0.0);
    for node in &world.servers.nodes {
        let seen = measures(node.metrics).await?;
        damaged += seen["oak_objects_damaged"];
        healed += seen["oak_objects_healed_total"];
        checked += seen["oak_objects_checked_total"];
    }
    if faults.contains(&0) {
        return Err("the soak was too short to cause every kind of trouble".into());
    }
    let mut found = Findings::default();
    found.set("lost", kept.lost as f64);
    found.set("longest_wait_s", kept.longest.as_secs_f64());
    found.set("damaged", damaged);
    found.set("memory_growth", late / early.unwrap_or(late).max(1.0));
    let [killed, frozen, flipped, stopped] = faults;
    found.note(format!(
        "{minutes} minutes, {} accepted writes read back from all {NODES} servers; servers were \
         killed {killed} times, frozen {frozen} times, stopped {stopped} times, and a stored byte \
         was changed {flipped} times",
        kept.accepted
    ));
    found.note(format!(
        "{healed} objects were healed since the last restarts, {checked} checked; \
         memory went from {:.0} to {late:.0} MB; {failed} of {reads} reads failed or took over 10 s",
        early.unwrap_or(late)
    ));
    kept.complaints.into_iter().for_each(|complaint| found.note(complaint));
    Ok(found)
}
