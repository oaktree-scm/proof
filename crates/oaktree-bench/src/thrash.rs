use crate::load::{Lane, flat_out};
use crate::machine::{Effort, Watch, memory_mb};
use crate::report::Findings;
use crate::world::{NO_ONE_IS_SLOWED_DOWN, Programs, World, text};
use oaktree_cluster::state::CACHE_BYTES;
use oaktree_crypto::ObjectId;
use oaktree_storage::placement::SHARED;
use oaktree_testing::processes::{Process, Shape};
use oaktree_testing::{Any, Bench, Person};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const PEOPLE: usize = 60;
const REPOS: usize = 300;
const LOOK_EVERY: Duration = Duration::from_secs(5);
const FILES: usize = 400;
const STORES: &str = "cluster/shards";

#[derive(Default)]
struct Accepted {
    tip: Option<ObjectId>,
    changes: usize,
    issues: usize,
    last: (String, String),
}

#[derive(Default)]
struct Tally {
    done: AtomicU64,
    has_failed: AtomicBool,
}

struct Worker {
    who: Person,
    repo: String,
    number: usize,
    bench: Bench,
    turn: usize,
    last: (String, String),
    accepted: Arc<Mutex<Accepted>>,
    tally: Arc<Tally>,
}

fn same(what: &str, found: &Value, expected: &Value) -> Any<()> {
    if found == expected {
        return Ok(());
    }
    Err(format!("{what}: expected {expected}, found {found}").into())
}

impl Worker {
    fn at(&self, more: Value) -> Value {
        let mut all = json!({ "org": self.who.name, "repo": self.repo });
        if let (Value::Object(all), Value::Object(more)) = (&mut all, more) {
            all.extend(more);
        }
        all
    }

    fn accept(&self, change: impl FnOnce(&mut Accepted)) {
        change(&mut self.accepted.lock().unwrap_or_else(PoisonError::into_inner));
    }

    fn tip(&self) -> Option<ObjectId> {
        self.accepted.lock().unwrap_or_else(PoisonError::into_inner).tip
    }

    async fn land(&mut self) -> Any<()> {
        let place = self.turn * 7 + self.number;
        let files = [0, 1, 2].map(|part| {
            let file = (place + part * 131) % FILES;
            (format!("src/part{}/file{file}.rs", file % 23), text(self.turn << 20 | self.number << 4 | part))
        });
        let changed = files.each_ref().map(|(path, text)| (path.as_str(), Some(text.as_bytes())));
        let made = self.bench.change(&self.who.name, &self.who.key, self.tip(), &changed, "Change some files")?;
        let change = made.id;
        let landed = self.who.land(&self.who.name, &self.repo, made).await?;
        if landed != change {
            return Err(format!("{change} landed as {landed}").into());
        }
        [self.last, _, _] = files;
        let last = self.last.clone();
        self.accept(|accepted| {
            accepted.tip = Some(change);
            accepted.changes += 1;
            accepted.last = last;
        });
        Ok(())
    }

    async fn read_back(&self) -> Any<()> {
        let (path, text) = &self.last;
        let found = self.who.ask("file.read", self.at(json!({ "revision": "main", "path": path }))).await?;
        same(path, &found["text"], &json!(text))
    }

    async fn look_at_history(&self) -> Any<()> {
        let found = self.who.ask("change.log", self.at(json!({ "revision": "main", "limit": 5 }))).await?;
        same("the newest change", &found["items"][0]["id"], &json!(self.tip()))
    }

    async fn write_an_issue(&self) -> Any<()> {
        let title = format!("Look at turn {}", self.turn);
        let made = self.who.ask("issue.create", self.at(json!({ "title": title }))).await?;
        self.accept(|accepted| accepted.issues += 1);
        let found = self.who.ask("issue.get", self.at(json!({ "number": made["number"] }))).await?;
        same("the title of an issue", &found["title"], &json!(title))
    }
}

impl Lane for Worker {
    async fn step(&mut self) -> Any<()> {
        self.turn += 1;
        let result = match self.turn % 8 {
            1..=4 => self.land().await,
            5 | 6 => self.read_back().await,
            7 => self.look_at_history().await,
            _ => self.write_an_issue().await,
        };
        match result {
            Ok(()) => _ = self.tally.done.fetch_add(1, Ordering::Relaxed),
            Err(_) => self.tally.has_failed.store(true, Ordering::Relaxed),
        }
        result
    }
}

struct Part {
    steps: u64,
    each: f64,
    memory: f64,
    said: String,
}

async fn watch_part(
    world: &World,
    tally: &Tally,
    is_over: impl Fn(u64) -> Any<bool>,
) -> Any<Part> {
    let servers: Vec<u32> = world.servers.nodes.iter().filter_map(Process::id).collect();
    let before = tally.done.load(Ordering::Relaxed);
    let (effort, watch) = (Effort::start(servers.iter().copied())?, Watch::start());
    let (began, mut steps) = (Instant::now(), 0);
    while !tally.has_failed.load(Ordering::Relaxed) && !is_over(steps)? {
        tokio::time::sleep(LOOK_EVERY).await;
        steps = tally.done.load(Ordering::Relaxed) - before;
    }
    let (time, spent, usage) = (began.elapsed(), effort.stop()?, watch.stop());
    let memory = servers.iter().copied().map(memory_mb).sum();
    let each = spent.instructions / 1e6 / steps.max(1) as f64;
    let said = format!(
        "{steps} steps, {:.0} a second, {each:.1} million instructions each, {memory:.0} MB of memory; {}",
        steps as f64 / time.as_secs_f64(),
        usage.describe()
    );
    Ok(Part { steps, each, memory, said })
}

fn stores_outgrew_their_caches(world: &World) -> Any<bool> {
    let shared = format!("{SHARED}.redb");
    for node in &world.servers.nodes {
        let mut sizes = Vec::new();
        for entry in fs::read_dir(node.dir.join(STORES))? {
            let entry = entry?;
            let is_store = entry.path().extension().is_some_and(|kind| kind == "redb");
            if is_store && entry.file_name() != shared.as_str() {
                sizes.push(entry.metadata().map_or(0, |file| file.len()));
            }
        }
        if sizes.is_empty() || sizes.iter().any(|size| *size <= CACHE_BYTES as u64) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn on_disk(dir: &Path) -> Any<u64> {
    let mut total = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let size = match entry.file_type()?.is_dir() {
            true => on_disk(&entry.path()),
            false => entry.metadata().map(|file| file.blocks() * 512).map_err(Into::into),
        };
        total += match size {
            Err(_) if !entry.path().exists() => 0,
            size => size?,
        };
    }
    Ok(total)
}

async fn count(who: &Person, operation: &str, mut page: Value) -> Any<usize> {
    let mut length = 0;
    loop {
        let found = who.ask(operation, page.clone()).await?;
        length += found["items"].as_array().map_or(0, Vec::len);
        if found["next"].is_null() {
            return Ok(length);
        }
        page["after"] = found["next"].clone();
    }
}

async fn is_whole(node: &Process, person: &Person, repo: &str, accepted: &Accepted) -> Any<()> {
    let who = node.person(&person.name, &person.key)?;
    let main = json!({ "org": person.name, "repo": repo, "revision": "main" });
    let with = |more: &str, value: Value| {
        let mut all = main.clone();
        all[more] = value;
        all
    };
    same("the branch", &who.ask("ref.get", main.clone()).await?, &json!(accepted.tip))?;
    let (path, text) = &accepted.last;
    let file = who.ask("file.read", with("path", json!(path))).await?;
    same(path, &file["text"], &json!(text))?;
    let length = count(&who, "change.log", with("limit", json!(1000))).await?;
    same("the length of the history", &json!(length), &json!(accepted.changes))?;
    let all = json!({ "org": person.name, "repo": repo, "limit": 1000 });
    let issues = count(&who, "issue.list", all).await?;
    same("the number of issues", &json!(issues), &json!(accepted.issues))
}

pub async fn thrash(programs: &Programs) -> Any<Findings> {
    let shape = Shape {
        nodes: 3,
        shards: 16,
        settings: NO_ONE_IS_SLOWED_DOWN,
        ..Shape::default()
    };
    let world = World::open(programs, &shape, PEOPLE).await?;
    let tally = Arc::<Tally>::default();
    let (mut workers, mut repos) = (Vec::new(), Vec::new());
    for number in 0..REPOS {
        let person = &world.people[number % PEOPLE];
        let node = &world.servers.nodes[number % world.servers.nodes.len()];
        let accepted = Arc::<Mutex<Accepted>>::default();
        let worker = Worker {
            who: node.person(&person.name, &person.key)?,
            repo: format!("busy{number}"),
            number,
            bench: Bench::default(),
            turn: 0,
            last: Default::default(),
            accepted: Arc::clone(&accepted),
            tally: Arc::clone(&tally),
        };
        worker.who.ask("repo.create", json!({ "org": person.name, "name": worker.repo })).await?;
        repos.push((person, worker.repo.clone(), accepted));
        workers.push(worker);
    }
    let goes_on = Arc::new(AtomicBool::new(true));
    let still = Arc::clone(&goes_on);
    let working = tokio::spawn(flat_out(workers, move || still.load(Ordering::Relaxed)));
    let filling = watch_part(&world, &tally, |_| stores_outgrew_their_caches(&world)).await?;
    let half = filling.steps / 2;
    let middle = watch_part(&world, &tally, |steps| Ok(steps >= half)).await?;
    let last = watch_part(&world, &tally, |steps| Ok(steps >= half)).await?;
    goes_on.store(false, Ordering::Relaxed);
    let mut outcome = working.await??;

    for node in &world.servers.nodes {
        node.kill()?;
    }
    let killed = Instant::now();
    for node in &world.servers.nodes {
        node.start()?;
    }
    for node in &world.servers.nodes {
        node.is_ready().await?;
    }
    let away = killed.elapsed();
    let mut found = Findings::default();
    let (mut lost, mut changes, mut issues) = (0, 0, 0);
    for (person, repo, accepted) in &repos {
        let accepted = std::mem::take(&mut *accepted.lock().unwrap_or_else(PoisonError::into_inner));
        changes += accepted.changes;
        issues += accepted.issues;
        for node in &world.servers.nodes {
            if let Err(error) = is_whole(node, person, repo, &accepted).await {
                lost += 1;
                if lost < 5 {
                    found.note(format!("{}/{repo}: {error}", person.name));
                }
            }
        }
    }
    let kept: u64 = world.servers.nodes.iter().map(|node| on_disk(&node.dir)).sum::<Any<u64>>()?;
    found.set("lost", f64::from(lost));
    found.set("failed", outcome.failed as f64);
    found.set("restart_s", away.as_secs_f64());
    found.set("costlier", last.each / filling.each);
    found.set("memory_growth", last.memory / middle.memory);
    found.set("disk_kb", kept as f64 / 1024.0 / (changes + issues).max(1) as f64);
    found.note(format!(
        "{changes} landings of 3 files and {issues} issues in {REPOS} repositories, with every \
         answer checked; then all servers were killed at once, and after they came back each \
         repository was checked on each of them",
    ));
    found.note(format!(
        "half of the steps took under {:.1} ms and 99 of 100 under {:.0} ms",
        outcome.at_ms(0.5),
        outcome.at_ms(0.99)
    ));
    found.note(format!("until every store had outgrown its cache: {}", filling.said));
    found.note(format!("the first half of as much work again: {}", middle.said));
    found.note(format!("the second half: {}", last.said));
    found.errors(&outcome);
    Ok(found)
}
