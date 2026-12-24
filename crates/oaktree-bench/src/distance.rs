use crate::load::{Lane, Outcome, at_rate};
use crate::report::Findings;
use crate::trouble::{NODES, Writing};
use crate::world::{Programs, World};
use oaktree_testing::Any;
use oaktree_testing::processes::{Shape, inside_address};
use std::net::Ipv4Addr;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

const INSIDE: &str = "OAK_BENCH_OWN_NETWORK";
const REPOS: usize = 100;
const PER_SECOND: f64 = 100.0;
const ALONE: usize = 30;
const ONE_WAY: &str = "15ms";
const VARYING: &str = "3ms";
const LOSS: &str = "0.5%";
const CUT_FOR: Duration = Duration::from_secs(8);

pub fn has_own_network() -> bool {
    std::env::var_os(INSIDE).is_some()
}

pub fn run_in_own_network(seconds: u32, out: &Path) -> Any<ExitStatus> {
    Ok(Command::new("unshare")
        .args(["--user", "--map-root-user", "--net", "--"])
        .arg(std::env::current_exe()?)
        .args(["far-apart", "--seconds", &seconds.to_string(), "--out"])
        .arg(out)
        .env(INSIDE, "1")
        .status()?)
}

fn network(line: &str) -> Any<()> {
    let mut words = line.split_whitespace();
    let program = words.next().ok_or("no command")?;
    let output = Command::new(program).args(words).output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("{line}: {}", String::from_utf8_lossy(&output.stderr)).into())
    }
}

fn send(from: Ipv4Addr, way: usize) -> Any<()> {
    network(&format!(
        "tc filter replace dev lo protocol ip parent 1: prio {} u32 match ip src {from}/32 \
         match ip dst 127.0.1.0/24 flowid 1:{way}",
        from.octets()[3]
    ))
}

const FAR: usize = 2;
const NOWHERE: usize = 3;

fn stretch() -> Any<()> {
    network("ip link set lo up")?;
    network("tc qdisc add dev lo root handle 1: prio bands 3 priomap 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0")?;
    network(&format!(
        "tc qdisc add dev lo parent 1:{FAR} netem delay {ONE_WAY} {VARYING} loss {LOSS} limit 100000"
    ))?;
    network(&format!("tc qdisc add dev lo parent 1:{NOWHERE} netem loss 100%"))?;
    (0..NODES).try_for_each(|number| send(inside_address(number)?, FAR))
}

pub async fn far_apart(programs: &Programs, seconds: usize) -> Any<Findings> {
    stretch()?;
    let shape = Shape {
        nodes: NODES,
        shards: 16,
        own_addresses: true,
        ..Shape::default()
    };
    let world = World::open(programs, &shape, 6).await?;
    world.servers.settle().await?;
    let steps = (seconds * PER_SECOND as usize / REPOS).max(1);
    let mut lanes = world.landings(REPOS, steps + 1).await?;
    let mut alone = Outcome::default();
    for lane in lanes.iter_mut().take(ALONE) {
        let began = Instant::now();
        let result = lane.step().await;
        alone.note(result, began.elapsed());
    }
    let mut done = at_rate(lanes, PER_SECOND, steps).await?;

    let writing = Writing::start(&world, 12, Duration::from_millis(20)).await?;
    for number in 0..NODES {
        tokio::time::sleep(CUT_FOR).await;
        send(inside_address(number)?, NOWHERE)?;
        tokio::time::sleep(CUT_FOR).await;
        send(inside_address(number)?, FAR)?;
    }
    tokio::time::sleep(CUT_FOR).await;
    let kept = writing.finish(&world).await?;

    let mut found = Findings::default();
    found.set("p99_ms", done.at_ms(0.99));
    found.set("failed", done.failed as f64);
    found.set("longest_wait_s", kept.longest.as_secs_f64());
    found.set("lost", kept.lost as f64);
    found.note(format!(
        "everything the {NODES} servers send each other takes {ONE_WAY} give or take {VARYING}, and \
         {LOSS} of the packets are lost, as between cities a few hundred kilometres apart"
    ));
    found.note(format!("a landing while nothing else goes on: half took under {:.0} ms", alone.at_ms(0.5)));
    found.note(format!(
        "{} landings at {PER_SECOND} a second: half took under {:.0} ms, 95% under {:.0} ms",
        done.done(),
        done.at_ms(0.5),
        done.at_ms(0.95)
    ));
    found.note(format!(
        "then each server in turn could send nothing to the others for {} seconds while 12 writers \
         worked; {} accepted writes were read back from all {NODES}",
        CUT_FOR.as_secs(),
        kept.accepted
    ));
    found.errors(&done);
    kept.complaints.into_iter().for_each(|complaint| found.note(complaint));
    Ok(found)
}
