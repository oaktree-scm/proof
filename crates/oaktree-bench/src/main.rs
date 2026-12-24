mod cloning;
mod landing;
mod load;
mod machine;
mod reading;
mod report;
mod trouble;
mod world;

use clap::{Parser, ValueEnum};
use oaktree_testing::Any;
use report::Findings;
use std::path::PathBuf;
use std::process::ExitCode;
use world::Programs;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Scenario {
    Landing,
    CachedRead,
    LostLeader,
    Clone,
    Checkout,
    Shards,
    Hostile,
    Soak,
}

#[derive(Parser)]
#[command(name = "oak-bench", about = "Measures the released programs against fixed limits")]
struct Cli {
    #[arg(help = "What to measure; everything except the soak unless given")]
    scenarios: Vec<Scenario>,
    #[arg(long, default_value_t = 30, help = "How long each kind of load lasts")]
    seconds: usize,
    #[arg(long, default_value_t = 60, help = "How long the soak lasts")]
    minutes: usize,
    #[arg(long, default_value = ".", help = "Where to write results.json and RESULTS.md")]
    out: PathBuf,
}

async fn measure(scenario: Scenario, programs: &Programs, cli: &Cli) -> Any<Findings> {
    match scenario {
        Scenario::Landing => landing::landing(programs, cli.seconds).await,
        Scenario::CachedRead => reading::cached_read(programs, cli.seconds).await,
        Scenario::LostLeader => trouble::lost_leader(programs, cli.seconds).await,
        Scenario::Clone => cloning::clone(programs).await,
        Scenario::Checkout => cloning::checkout(programs).await,
        Scenario::Shards => landing::shards(programs, cli.seconds).await,
        Scenario::Hostile => trouble::hostile(programs, cli.seconds).await,
        Scenario::Soak => trouble::soak(programs, cli.minutes).await,
    }
}

async fn run(cli: &Cli) -> Any<bool> {
    let programs = Programs::find()?;
    let usual = Scenario::value_variants().iter().filter(|one| **one != Scenario::Soak);
    let chosen: Vec<Scenario> = match cli.scenarios.is_empty() {
        true => usual.copied().collect(),
        false => cli.scenarios.clone(),
    };
    let mut is_met = true;
    for scenario in chosen {
        let value = scenario.to_possible_value().ok_or("a scenario without a name")?;
        println!("{}", value.get_name());
        let findings = measure(scenario, &programs, cli).await?;
        let section = report::judge(value.get_name(), findings)?;
        section.print();
        is_met &= section.is_met();
        report::save(&cli.out, section)?;
    }
    Ok(is_met)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(&Cli::parse()).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("oak-bench: {error}");
            ExitCode::from(2)
        }
    }
}
