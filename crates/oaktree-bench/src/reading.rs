use crate::load::{Lane, at_rate};
use crate::machine::Watch;
use crate::report::Findings;
use crate::world::{Programs, World, dice, text};
use oaktree_client::SOCKET;
use oaktree_crypto::{ObjectId, TrustedRoots};
use oaktree_protocol::{FetchRequest, WantedObject};
use oaktree_storage::{ObjectKind, RawCasWireFrame};
use oaktree_testing::processes::Shape;
use oaktree_testing::scrape::{Measures, measures};
use oaktree_testing::{Any, Bench, Person, free_address};
use serde_json::json;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const FILES: usize = 10_000;
const OBJECTS_IN_A_FILE: usize = 2;
const LANES: usize = 64;
const PER_SECOND: f64 = 2000.0;

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

struct Reader {
    who: Person,
    ids: Arc<Vec<ObjectId>>,
}

async fn read(who: &Person, ids: &[ObjectId]) -> Any<usize> {
    let request = FetchRequest {
        change: None,
        objects: ids.iter().map(|id| WantedObject { id: *id, path: None }).collect(),
        with_contents: true,
        held: Vec::new(),
    };
    let mut found = 0;
    let count = |frames: Vec<RawCasWireFrame>| {
        found += frames.len();
        Ok(())
    };
    who.client.fetch_objects(&who.name, "big", &request, count).await?;
    Ok(found)
}

impl Lane for Reader {
    async fn step(&mut self) -> Any<()> {
        let at = dice() % self.ids.len();
        if read(&self.who, &self.ids[at..=at]).await? != OBJECTS_IN_A_FILE {
            return Err("an object came without its contents".into());
        }
        Ok(())
    }
}

pub async fn cached_read(programs: &Programs, seconds: usize) -> Any<Findings> {
    let shape = Shape {
        nodes: 3,
        shards: 16,
        settings: "",
        ..Shape::default()
    };
    let world = World::open(programs, &shape, 1).await?;
    let (server, ana) = (&world.servers.nodes[0], &world.people[0]);
    ana.ask("repo.create", json!({ "org": ana.name, "name": "big" })).await?;
    let files: Vec<(String, String)> =
        (0..FILES).map(|n| (format!("d{}/f{n}.rs", n % 100), text(n))).collect();
    let files: Vec<(&str, Option<&[u8]>)> =
        files.iter().map(|(path, text)| (path.as_str(), Some(text.as_bytes()))).collect();
    let made = Bench::default().change(&ana.name, &ana.key, None, &files, "Many files")?;
    let descriptors = made.frames.iter().filter(|frame| frame.kind == ObjectKind::BlobDescriptor).map(|frame| frame.id);
    let ids: Arc<Vec<ObjectId>> = Arc::new(descriptors.collect());
    ana.land(&ana.name, "big", made).await?;

    let dir = world.servers.path().join("cache");
    let (socket, metrics) = (dir.join("run/cache.sock"), free_address()?);
    std::fs::create_dir_all(&dir)?;
    let log = std::fs::File::create(dir.join("log"))?;
    let _cache = Running(
        Command::new(&programs.server)
            .args(["cache", "--upstream", &server.url(), "--metrics-listen", &metrics.to_string()])
            .arg("--data-dir")
            .arg(&dir)
            .arg("--socket")
            .arg(&socket)
            .arg("--trust")
            .arg(server.certificate())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()?,
    );
    while tokio::net::UnixStream::connect(&socket).await.is_err() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let through = format!("{SOCKET}{}", socket.display());
    let near = || -> Any<Person> {
        let mut who = server.person(&ana.name, &ana.key)?;
        who.client = who.client.through_cache(&through, &TrustedRoots::System)?;
        Ok(who)
    };
    let first = near()?;
    for part in ids.chunks(1000) {
        read(&first, part).await?;
    }
    let mut lanes = Vec::new();
    for _ in 0..LANES {
        let who = near()?;
        read(&who, &ids[..1]).await?;
        lanes.push(Reader {
            who,
            ids: Arc::clone(&ids),
        });
    }
    let before = measures(metrics).await?;
    let steps = seconds * PER_SECOND as usize / LANES;
    let watch = Watch::start();
    let mut done = at_rate(lanes, PER_SECOND, steps).await?;
    let usage = watch.stop();
    let after = measures(metrics).await?;
    let grew = |name: &str| {
        let read = |all: &Measures| all.get(name).copied().unwrap_or(0.0);
        read(&after) - read(&before)
    };
    let (served, fetched) = (grew("oak_cache_served_total"), grew("oak_cache_fetched_total"));
    let mut found = Findings::default();
    found.set("p99_ms", done.at_ms(0.99));
    found.set("failed", done.failed as f64);
    let asked = (done.done() * OBJECTS_IN_A_FILE).max(1) as f64;
    found.set("from_cache", (served.min(asked - fetched) / asked).max(0.0));
    found.note(format!(
        "{} reads at {:.0}/s of {FILES} files, in random order, through a socket; \
         the main server checked permission each time",
        done.done(),
        done.per_second()
    ));
    found.note(format!("half took under {:.2} ms", done.at_ms(0.5)));
    found.note(format!(
        "the readers received {asked:.0} objects; the cache counted {served:.0} served and \
         {fetched:.0} fetched from the main server"
    ));
    found.errors(&done);
    found.used(&usage);
    Ok(found)
}
