mod cloning;
mod landing;
mod load;
mod machine;
mod reading;
mod report;
mod trouble;
mod world;

use clap::{Parser, ValueEnum};
use oaktree_client::{now_ns, time_text};
use oaktree_testing::Any;
use report::{Findings, Overall};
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
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(5..), help = "How long each kind of load lasts")]
    seconds: u32,
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(5..), help = "How long the soak lasts")]
    minutes: u32,
    #[arg(long, default_value = ".", help = "Where to write results.json and RESULTS.md")]
    out: PathBuf,
}

async fn measure(scenario: Scenario, programs: &Programs, cli: &Cli) -> Any<Findings> {
    let (seconds, minutes) = (usize::try_from(cli.seconds)?, usize::try_from(cli.minutes)?);
    match scenario {
        Scenario::Landing => landing::landing(programs, seconds).await,
        Scenario::CachedRead => reading::cached_read(programs, seconds).await,
        Scenario::LostLeader => trouble::lost_leader(programs, seconds).await,
        Scenario::Clone => cloning::clone(programs).await,
        Scenario::Checkout => cloning::checkout(programs).await,
        Scenario::Shards => landing::shards(programs, seconds).await,
        Scenario::Hostile => trouble::hostile(programs, seconds).await,
        Scenario::Soak => trouble::soak(programs, minutes).await,
    }
}

async fn run(cli: &Cli) -> Any<Overall> {
    let programs = Programs::find()?;
    let usual = Scenario::value_variants().iter().filter(|one| **one != Scenario::Soak);
    let chosen: Vec<Scenario> = match cli.scenarios.is_empty() {
        true => usual.copied().collect(),
        false => cli.scenarios.clone(),
    };
    let fingerprint = programs.fingerprint()?;
    let mut overall = Overall::Met;
    for scenario in chosen {
        let value = scenario.to_possible_value().ok_or("a scenario without a name")?;
        println!("{}", value.get_name());
        let findings = measure(scenario, &programs, cli).await?;
        let how = match scenario {
            Scenario::Clone | Scenario::Checkout => String::new(),
            Scenario::Soak => format!(" for {} minutes", cli.minutes),
            _ => format!(" with {} seconds of load", cli.seconds),
        };
        let measured = format!("{}{how}, {fingerprint}", time_text(now_ns()));
        let section = report::judge(value.get_name(), findings, measured)?;
        section.print();
        overall = overall.max(section.overall());
        report::save(&cli.out, section)?;
    }
    Ok(overall)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(&Cli::parse()).await {
        Ok(Overall::Met) => ExitCode::SUCCESS,
        Ok(Overall::Missed) => ExitCode::FAILURE,
        Ok(Overall::Undecided) => ExitCode::from(3),
        Err(error) => {
            eprintln!("oak-bench: {error}");
            ExitCode::from(2)
        }
    }
}
