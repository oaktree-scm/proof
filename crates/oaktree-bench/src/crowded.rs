use crate::report::Findings;
use crate::world::{Programs, World, text};
use oaktree_crypto::ObjectId;
use oaktree_testing::processes::Shape;
use oaktree_testing::{Any, Bench, Made, Person};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use tokio::task::JoinSet;

const THINGS: usize = 40_000;
const AT_ONCE: usize = 64;
const PROBES: usize = 60;
const FOLDERS: usize = 97;
const REPOS: [&str; 2] = ["quiet", "crowded"];

struct Place {
    who: Person,
    repo: &'static str,
    first: ObjectId,
}

impl Place {
    fn with(&self, more: Value) -> Value {
        let mut input = json!({ "org": self.who.name, "repo": self.repo });
        if let (Value::Object(input), Value::Object(more)) = (&mut input, more) {
            input.extend(more);
        }
        input
    }

    async fn ask(&self, name: &str, more: Value) -> Any<Value> {
        Ok(self.who.ask(name, self.with(more)).await?)
    }

    fn change(&self, number: usize) -> Any<Made> {
        let path = format!("d{}/f{number}.rs", number % FOLDERS);
        let text = text(number);
        let files: [(&str, Option<&[u8]>); 1] = [(&path, Some(text.as_bytes()))];
        let bench = Bench::default();
        bench.know(self.first, 0);
        bench.change(&self.who.name, &self.who.key, Some(self.first), &files, "Add a file")
    }

    async fn land(&self, number: usize) -> Any<()> {
        self.who.land(&self.who.name, self.repo, self.change(number)?).await?;
        Ok(())
    }

    async fn review(&self, number: usize) -> Any<()> {
        let made = self.change(number)?;
        self.who.client.upload_objects(&self.who.name, self.repo, made.frames.into_iter().map(Ok)).await?;
        let review = json!({ "title": format!("Review {number}"), "branch": "main", "changes": [made.id] });
        self.ask("review.create", review).await?;
        Ok(())
    }

    async fn add(&self, number: usize) -> Any<()> {
        match number % 4 {
            0 => self.land(number).await?,
            1 => self.review(number).await?,
            2 => drop(self.ask("issue.create", json!({ "title": format!("Issue {number}") })).await?),
            _ => {
                let branch = json!({ "name": format!("heads/work/{number}"), "target": self.first });
                self.ask("ref.set", branch).await?;
            }
        }
        Ok(())
    }

    async fn timed(&self, kind: usize, number: usize) -> Any<(&'static str, f64)> {
        let looks = [
            ("issue.list", json!({ "limit": 20 })),
            ("review.list", json!({ "limit": 20 })),
            ("ref.list", json!({ "prefix": "heads/", "limit": 20 })),
            ("change.log", json!({ "revision": "main", "limit": 20 })),
            ("file.read", json!({ "revision": "main", "path": "a.txt" })),
        ];
        let started = Instant::now();
        let name = match looks.get(kind) {
            Some((name, input)) => {
                self.ask(name, input.clone()).await?;
                *name
            }
            None if kind == looks.len() => {
                self.review(number).await?;
                "review.create"
            }
            None => {
                self.land(number).await?;
                LAND
            }
        };
        Ok((name, started.elapsed().as_secs_f64() * 1000.0))
    }
}

const KINDS: usize = 7;
const LAND: &str = "change.land";

fn middle(all: &mut [f64]) -> f64 {
    all.sort_by(f64::total_cmp);
    all.get(all.len() / 2).copied().unwrap_or(f64::INFINITY)
}

pub async fn crowded(programs: &Programs) -> Any<Findings> {
    let shape = Shape {
        nodes: 3,
        shards: 16,
        settings: "",
        ..Shape::default()
    };
    let world = World::open(programs, &shape, 1).await?;
    let person = &world.people[0];
    let mut places = Vec::new();
    for repo in REPOS {
        let who = world.servers.nodes[0].person(&person.name, &person.key)?;
        who.ask("repo.create", json!({ "org": who.name, "name": repo })).await?;
        let files: [(&str, Option<&[u8]>); 1] = [("a.txt", Some(b"one\n"))];
        let made = Bench::default().change(&who.name, &who.key, None, &files, "Start")?;
        let first = made.id;
        who.land(&who.name, repo, made).await?;
        places.push(Arc::new(Place { who, repo, first }));
    }
    let started = Instant::now();
    let next = Arc::new(AtomicUsize::new(0));
    let mut working = JoinSet::new();
    for _ in 0..AT_ONCE {
        let (place, next) = (Arc::clone(&places[1]), Arc::clone(&next));
        working.spawn(async move {
            loop {
                let number = next.fetch_add(1, Ordering::Relaxed);
                if number >= THINGS {
                    return Any::Ok(());
                }
                place.add(number).await?;
            }
        });
    }
    while let Some(done) = working.join_next().await {
        done??;
    }
    let filled = started.elapsed().as_secs_f64();
    let mut took: BTreeMap<&str, [Vec<f64>; 2]> = BTreeMap::new();
    for probe in 0..PROBES {
        for kind in 0..KINDS {
            for (side, place) in places.iter().enumerate() {
                let (name, ms) = place.timed(kind, THINGS + probe * KINDS + kind).await?;
                took.entry(name).or_default()[side].push(ms);
            }
        }
    }
    let mut found = Findings::default();
    let mut slowest: f64 = 0.0;
    let mut said = Vec::new();
    for (name, [quiet, crowded]) in &mut took {
        let (quiet, crowded) = (middle(quiet), middle(crowded));
        if *name == LAND {
            found.set("landing", crowded / quiet);
        } else {
            slowest = slowest.max(crowded / quiet);
        }
        said.push(format!("{name} {quiet:.1} and {crowded:.1} ms"));
    }
    found.set("anything_else", slowest);
    found.note(format!(
        "one repository got {THINGS} landings, open reviews, issues and branches in {filled:.0} s, \
         the other has one change; middle of {PROBES} each in turn: {}",
        said.join(", ")
    ));
    Ok(found)
}
