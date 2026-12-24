use crate::report::Findings;
use crate::world::{Programs, World, text};
use oaktree_testing::processes::Shape;
use oaktree_testing::{Any, Bench, Person};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

const FILES: usize = 5000;
const FOLDERS: usize = 100;
const MORE_CHANGES: usize = 2000;
const TIMES: usize = 5;
const LARGE: usize = 50_000;

struct Desk<'a> {
    programs: &'a Programs,
    home: &'a Path,
    url: String,
    certificate: String,
}

impl Desk<'_> {
    fn oak(&self, dir: &Path, words: &[&str]) -> Any<f64> {
        let started = Instant::now();
        let done = Command::new(&self.programs.oak)
            .args(words)
            .current_dir(dir)
            .env("OAK_HOME", self.home.join("oak-home"))
            .env_remove("OAK_SERVER")
            .env_remove("OAK_TOKEN")
            .output()?;
        if !done.status.success() {
            let said = String::from_utf8_lossy(&done.stderr);
            return Err(format!("oak {}: {said}", words.join(" ")).into());
        }
        Ok(started.elapsed().as_secs_f64())
    }

    fn clone(&self, name: &str, into: &str, more: &[&str]) -> Any<f64> {
        let address = format!("{}/{name}", self.url);
        let words = ["clone", &address, into, "--trust", &self.certificate];
        self.oak(self.home, &[&words, more].concat())
    }
}

impl Drop for Desk<'_> {
    fn drop(&mut self) {
        if self.home.join("large/d0").exists() {
            let _ = self.oak(self.home, &["unmount", "large"]);
        }
    }
}

fn middle(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    all.get(all.len() / 2).copied().unwrap_or(f64::INFINITY)
}

async fn fill(who: &Person, repo: &str, files: usize, more: usize) -> Any<()> {
    let public = json!({ "org": who.name, "name": repo, "visibility": "public" });
    who.ask("repo.create", public).await?;
    let path = |n: usize| format!("d{}/f{n}.rs", n % FOLDERS);
    let bench = Bench::default();
    let all: Vec<(String, String)> = (0..files).map(|n| (path(n), text(n))).collect();
    let all: Vec<(&str, Option<&[u8]>)> =
        all.iter().map(|(path, text)| (path.as_str(), Some(text.as_bytes()))).collect();
    let first = bench.change(&who.name, &who.key, None, &all, "Start")?;
    let mut tip = first.id;
    who.land(&who.name, repo, first).await?;
    let mut waiting = Vec::new();
    for number in 0..more {
        let n = (number / 2) % files;
        let content = if number % 2 == 0 { text(n + files) } else { text(n) };
        let place = path(n);
        let edit: [(&str, Option<&[u8]>); 1] = [(&place, Some(content.as_bytes()))];
        let made = bench.change(&who.name, &who.key, Some(tip), &edit, "Edit")?;
        tip = made.id;
        waiting.push(made);
        if waiting.len() == 50 || number + 1 == more {
            who.land_all(&who.name, repo, std::mem::take(&mut waiting)).await?;
        }
    }
    Ok(())
}

async fn open(programs: &Programs) -> Any<World> {
    let shape = Shape {
        nodes: 1,
        shards: 1,
        settings: "",
        ..Shape::default()
    };
    World::open(programs, &shape, 1).await
}

pub async fn clone(programs: &Programs) -> Any<Findings> {
    let world = open(programs).await?;
    let (server, ana) = (&world.servers.nodes[0], &world.people[0]);
    fill(ana, "short", FILES, 0).await?;
    fill(ana, "long", FILES, MORE_CHANGES).await?;
    let desk = Desk {
        programs,
        home: world.servers.path(),
        url: server.url(),
        certificate: server.certificate().display().to_string(),
    };
    let (mut short, mut long, mut part) = (Vec::new(), Vec::new(), Vec::new());
    let names = [format!("{}/short", ana.name), format!("{}/long", ana.name)];
    for time in 0..=TIMES {
        let own = [
            desk.clone(&names[0], &format!("short{time}"), &[])?,
            desk.clone(&names[1], &format!("long{time}"), &[])?,
            desk.clone(&names[0], &format!("part{time}"), &["--only", "d7"])?,
        ];
        if time > 0 {
            short.push(own[0]);
            long.push(own[1]);
            part.push(own[2]);
        }
    }
    let held = fs::read_dir(desk.home.join("part1/d7"))?.count();
    if held != FILES / FOLDERS {
        return Err(format!("the partial clone has {held} files").into());
    }
    let (short, long, part) = (middle(short), middle(long), middle(part));
    let mut found = Findings::default();
    found.set("history_ratio", long / short);
    found.set("sparse_share", part / short);
    found.note(format!(
        "{FILES} files: {:.0} ms with one change of history, {:.0} ms with {} changes, \
         {:.0} ms for one folder of {}; middle of {TIMES} runs each, \
         after a first run that is not counted",
        short * 1000.0,
        long * 1000.0,
        MORE_CHANGES + 1,
        part * 1000.0,
        FILES / FOLDERS
    ));
    Ok(found)
}

pub async fn checkout(programs: &Programs) -> Any<Findings> {
    let world = open(programs).await?;
    let (server, ana) = (&world.servers.nodes[0], &world.people[0]);
    fill(ana, "large", LARGE, 0).await?;
    let desk = Desk {
        programs,
        home: world.servers.path(),
        url: server.url(),
        certificate: server.certificate().display().to_string(),
    };
    desk.oak(desk.home, &["register", "ben", &desk.url, "--trust", &desk.certificate])?;
    let name = format!("{}/large", ana.name);
    let cloned = desk.clone(&name, "large", &["--virtual"])?;
    let dir = desk.home.join("large");
    let work = || -> Any<(f64, f64, f64)> {
        let started = Instant::now();
        let text = fs::read_to_string(dir.join("d7/f7.rs"))?;
        let first_read = started.elapsed().as_secs_f64();
        fs::write(dir.join("d7/f7.rs"), format!("{text}edited\n"))?;
        let status = middle((0..TIMES).map(|_| desk.oak(&dir, &["status"])).collect::<Any<_>>()?);
        let commit = desk.oak(&dir, &["commit", "-m", "Edit"])?;
        Ok((first_read, status, commit))
    };
    let (first_read, status, commit) = work()?;
    desk.oak(desk.home, &["unmount", "large"])?;
    let mut found = Findings::default();
    found.set("virtual_clone_s", cloned);
    found.set("status_ms", status * 1000.0);
    found.set("commit_ms", commit * 1000.0);
    found.note(format!(
        "{LARGE} files; status is the middle of {TIMES} runs, the clone and the commit are one run each; \
         the first read of a file took {:.1} ms",
        first_read * 1000.0
    ));
    Ok(found)
}
