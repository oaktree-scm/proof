use crate::load::{at_rate, flat_out};
use crate::machine::{Usage, Watch};
use crate::report::Findings;
use crate::world::{Programs, World};
use oaktree_testing::Any;
use oaktree_testing::processes::Shape;
use std::time::Duration;

const PEOPLE: usize = 10;
const REPOS: usize = 200;
const PER_SECOND: f64 = 1000.0;

pub async fn landing(programs: &Programs, seconds: usize) -> Any<Findings> {
    let shape = Shape {
        nodes: 3,
        shards: 16,
        settings: "",
        ..Shape::default()
    };
    let world = World::open(programs, &shape, PEOPLE).await?;
    let steps = seconds * PER_SECOND as usize / REPOS;
    let lanes = world.landings(REPOS, steps).await?;
    let watch = Watch::start();
    let mut done = at_rate(lanes, PER_SECOND, steps).await?;
    let usage = watch.stop();
    let mut found = Findings::default();
    found.set("p99_ms", done.at_ms(0.99));
    found.set("per_second", done.per_second());
    found.set("failed", done.failed as f64);
    found.note(format!(
        "{} landings of 3 files into {REPOS} repositories, 3 servers with a copy each",
        done.done()
    ));
    found.note(format!(
        "half took under {:.1} ms, 95% under {:.1} ms, 99.9% under {:.1} ms, all under {:.1} ms",
        done.at_ms(0.5),
        done.at_ms(0.95),
        done.at_ms(0.999),
        done.at_ms(1.0)
    ));
    found.errors(&done);
    found.used(&usage);
    Ok(found)
}

const LANES_PER_SHARD: usize = 48;
const MOST_A_SECOND: usize = 20;
const SERVERS_PER_SHARD: usize = 3;
const PERCENT_OF_A_CORE: u32 = 50;

async fn throughput(programs: &Programs, shards: usize, seconds: usize) -> Any<(f64, Usage)> {
    let shape = Shape {
        nodes: shards * SERVERS_PER_SHARD,
        shards,
        percent_of_a_core: Some(PERCENT_OF_A_CORE),
        ..Shape::default()
    };
    let world = World::open(programs, &shape, PEOPLE).await?;
    world.servers.settle().await?;
    let lanes = world.landings(shards * LANES_PER_SHARD, seconds * MOST_A_SECOND).await?;
    let watch = Watch::start();
    let done = flat_out(lanes, Duration::from_secs(u64::try_from(seconds)?)).await?;
    if done.failed > 0 {
        return Err(format!("{} landings failed: {:?}", done.failed, done.errors).into());
    }
    Ok((done.per_second(), watch.stop()))
}

pub async fn shards(programs: &Programs, seconds: usize) -> Any<Findings> {
    let mut found = Findings::default();
    found.note(format!(
        "{SERVERS_PER_SHARD} servers for each shard; every server may use {PERCENT_OF_A_CORE}% of one \
         processor core, so that adding servers adds what they can do together"
    ));
    let mut results = Vec::new();
    for shards in [1, 3, 6] {
        let (rate, usage) = throughput(programs, shards, seconds).await?;
        found.note(format!("{shards} shards: {rate:.0} landings/s; {}", usage.describe()));
        results.push((rate, usage));
    }
    let [(one, _), (three, with_three), (six, with_six)] = results.as_slice() else {
        return Err("a run is missing".into());
    };
    found.set_unless_full("three_share", three / (3.0 * one), with_three);
    found.set_unless_full("six_share", six / (2.0 * three), with_six);
    Ok(found)
}
