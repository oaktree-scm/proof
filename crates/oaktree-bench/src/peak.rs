use crate::load::{Lane, Outcome, flat_out};
use crate::machine::{Effort, Watch};
use crate::report::Findings;
use crate::world::{NO_ONE_IS_SLOWED_DOWN, Programs, World};
use oaktree_testing::processes::Shape;
use oaktree_testing::{Any, Person};
use serde_json::{Value, json};
use std::time::Duration;

const PEOPLE: usize = 40;
const REPOS: usize = 400;
const LOOKERS: usize = 200;
const MOST_FROM_ONE: usize = 20;

struct Looker {
    who: Person,
    input: Value,
}

impl Lane for Looker {
    async fn step(&mut self) -> Any<()> {
        self.who.ask("file.read", self.input.clone()).await?;
        Ok(())
    }
}

struct Peak {
    done: Outcome,
    instructions_each: f64,
    said: String,
}

async fn flat<L: Lane>(world: &World, lanes: Vec<L>, seconds: usize) -> Any<Peak> {
    let (effort, watch) = (Effort::start(world.servers.nodes.iter().filter_map(|node| node.id()))?, Watch::start());
    let done = flat_out(lanes, Duration::from_secs(u64::try_from(seconds)?)).await?;
    let (spent, usage) = (effort.stop()?, watch.stop());
    let said = format!(
        "{:.0} a second, {:.2} ms of processor time each on {:.1} cores; {}",
        done.per_second(),
        spent.cpu_seconds * 1000.0 / done.done().max(1) as f64,
        spent.cpu_seconds / done.lasted.as_secs_f64().max(1e-9),
        usage.describe()
    );
    Ok(Peak {
        instructions_each: spent.instructions / 1e6 / done.done().max(1) as f64,
        done,
        said,
    })
}

pub async fn peak(programs: &Programs, seconds: usize) -> Any<Findings> {
    let shape = Shape {
        nodes: 3,
        shards: 16,
        settings: NO_ONE_IS_SLOWED_DOWN,
        ..Shape::default()
    };
    let world = World::open(programs, &shape, PEOPLE).await?;
    let lanes = world.landings(REPOS, seconds * MOST_FROM_ONE).await?;
    let mut lookers = Vec::new();
    for number in 0..LOOKERS {
        let person = &world.people[number % PEOPLE];
        let node = &world.servers.nodes[number % world.servers.nodes.len()];
        lookers.push(Looker {
            who: node.person(&person.name, &person.key)?,
            input: json!({
                "org": person.name, "repo": format!("repo{number}"),
                "revision": "main", "path": "src/part0/file0.rs",
            }),
        });
    }
    let mut landing = flat(&world, lanes, seconds).await?;
    let mut looking = flat(&world, lookers, seconds).await?;
    let mut found = Findings::default();
    found.set("failed", (landing.done.failed + looking.done.failed) as f64);
    found.set("landing_instructions", landing.instructions_each);
    found.set("look_instructions", looking.instructions_each);
    for (what, peak) in [("landings of 3 files", &mut landing), ("reads of one file", &mut looking)] {
        found.note(format!("{what}: {}, half took under {:.1} ms", peak.said, peak.done.at_ms(0.5)));
        found.errors(&peak.done);
    }
    Ok(found)
}
