use crate::load::Lane;
use futures_util::future::try_join_all;
use oaktree_crypto::{HashDomain, fill_random, hash_domain};
use oaktree_testing::processes::{Processes, Shape};
use oaktree_testing::{Any, Bench, Made, Person};
use serde_json::json;
use std::collections::VecDeque;
use std::path::PathBuf;

const FILES_IN_A_CHANGE: usize = 3;
const LINES_IN_A_FILE: usize = 40;
const READY_AT_ONCE: usize = 25;
pub const NO_ONE_IS_SLOWED_DOWN: &str =
    "[limits]\nrequests_per_second = 1_000_000\nburst = 1_000_000\n";

pub struct Programs {
    pub server: PathBuf,
    pub oak: PathBuf,
}

impl Programs {
    pub fn find() -> Any<Self> {
        let own = std::env::current_exe()?;
        let dir = own.parent().ok_or("this program is nowhere")?;
        let found = Self {
            server: dir.join("oak-server"),
            oak: dir.join("oak"),
        };
        for path in [&found.server, &found.oak] {
            if !path.exists() {
                let reason = "build everything with 'cargo build --release' first";
                return Err(format!("{} is missing; {reason}", path.display()).into());
            }
        }
        Ok(found)
    }

    pub fn fingerprint(&self) -> Any<String> {
        let each = [("oak-server", &self.server), ("oak", &self.oak)].map(|(name, path)| {
            let id = hash_domain(HashDomain::Artifact, &std::fs::read(path)?).to_hex();
            Ok(format!("{name} {}", &id[..16]))
        });
        Ok(each.into_iter().collect::<Any<Vec<String>>>()?.join(", "))
    }
}

pub fn dice() -> usize {
    let mut bytes = [0u8; 8];
    drop(fill_random(&mut bytes));
    usize::from_le_bytes(bytes)
}

pub struct World {
    pub servers: Processes,
    pub people: Vec<Person>,
}

pub struct Landing {
    who: Person,
    repo: String,
    waiting: VecDeque<Made>,
}

impl Lane for Landing {
    async fn step(&mut self) -> Any<()> {
        let made = self.waiting.pop_front().ok_or("out of prepared changes")?;
        self.who.land(&self.who.name, &self.repo, made).await?;
        Ok(())
    }
}

pub fn text(seed: usize) -> String {
    (0..LINES_IN_A_FILE)
        .map(|line| format!("let value_{line} = {};\n", seed.wrapping_mul(2_654_435_761) ^ (line << 7)))
        .collect()
}

fn prepare(author: &Person, seed: usize, count: usize) -> Any<VecDeque<Made>> {
    let bench = Bench::default();
    let mut tip = None;
    let mut all = VecDeque::with_capacity(count);
    for number in 0..count {
        let files: Vec<(String, String)> = (0..FILES_IN_A_CHANGE)
            .map(|at| {
                let place = number * FILES_IN_A_CHANGE + at;
                let path = format!("src/part{}/file{}.rs", place % 23, place % 211);
                (path, text((seed << 24) ^ place))
            })
            .collect();
        let files: Vec<(&str, Option<&[u8]>)> =
            files.iter().map(|(path, text)| (path.as_str(), Some(text.as_bytes()))).collect();
        let made = bench.change(&author.name, &author.key, tip, &files, "Change some files")?;
        tip = Some(made.id);
        all.push_back(made);
    }
    Ok(all)
}

impl World {
    pub async fn open(programs: &Programs, shape: &Shape<'_>, people: usize) -> Any<Self> {
        let servers = Processes::start(&programs.server, shape).await?;
        let mut all = Vec::new();
        for number in 0..people {
            all.push(servers.nodes[0].register(&format!("person{number}")).await?);
        }
        Ok(Self {
            servers,
            people: all,
        })
    }

    async fn landing(&self, number: usize, each: usize) -> Any<Landing> {
        let person = &self.people[number % self.people.len()];
        let node = &self.servers.nodes[number % self.servers.nodes.len()];
        let who = node.person(&person.name, &person.key)?;
        let repo = format!("repo{number}");
        who.ask("repo.create", json!({ "org": who.name, "name": repo })).await?;
        let mut lane = tokio::task::spawn_blocking(move || {
            let waiting = prepare(&who, number, each + 1)?;
            Any::Ok(Landing { who, repo, waiting })
        })
        .await??;
        lane.step().await?;
        Ok(lane)
    }

    pub async fn landings(&self, repos: usize, each: usize) -> Any<Vec<Landing>> {
        let mut lanes = Vec::new();
        for group in (0..repos).collect::<Vec<_>>().chunks(READY_AT_ONCE) {
            let making = group.iter().map(|number| self.landing(*number, each));
            lanes.extend(try_join_all(making).await?);
        }
        Ok(lanes)
    }
}
