use crate::load::Outcome;
use crate::machine::{self, Usage};
use oaktree_testing::Any;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::Path;

const LIMITS: &str = include_str!("../limits.toml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limit {
    most: Option<f64>,
    least: Option<f64>,
    meaning: String,
}

type Limits = BTreeMap<String, BTreeMap<String, Limit>>;

#[derive(Serialize, Deserialize)]
struct Line {
    name: String,
    value: f64,
    limit: String,
    meaning: String,
    verdict: Verdict,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Met,
    Missed,
    MachineLimit(String),
}

#[derive(Serialize, Deserialize)]
pub struct Section {
    scenario: String,
    lines: Vec<Line>,
    notes: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Results {
    machine: String,
    sections: Vec<Section>,
}

#[derive(Default)]
pub struct Findings {
    measured: BTreeMap<&'static str, f64>,
    full: BTreeMap<&'static str, String>,
    notes: Vec<String>,
}

impl Findings {
    pub fn set(&mut self, name: &'static str, value: f64) {
        self.measured.insert(name, value);
    }

    pub fn set_unless_full(&mut self, name: &'static str, value: f64, usage: &Usage) {
        self.measured.insert(name, value);
        if let Some(reason) = usage.is_full() {
            self.full.insert(name, reason);
        }
    }

    pub fn errors(&mut self, outcome: &Outcome) {
        for error in &outcome.errors {
            self.note(format!("failed: {error}"));
        }
    }

    pub fn note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }

    pub fn used(&mut self, usage: &Usage) {
        self.note(usage.describe());
    }
}

fn limits() -> Any<Limits> {
    Ok(toml::from_str(LIMITS)?)
}

fn shown(value: f64) -> String {
    match value.abs() {
        _ if value.fract() == 0.0 => format!("{value}"),
        size if size >= 100.0 => format!("{value:.0}"),
        size if size >= 10.0 => format!("{value:.1}"),
        _ => format!("{value:.2}"),
    }
}

pub fn judge(scenario: &str, findings: Findings) -> Any<Section> {
    let mut limits = limits()?.remove(scenario).ok_or("no limits for this scenario")?;
    let mut lines = Vec::new();
    let mut full = findings.full;
    for (name, value) in findings.measured {
        let limit = limits.remove(name).ok_or_else(|| format!("{scenario}.{name} has no limit"))?;
        let is_low_enough = limit.most.is_none_or(|most| value <= most);
        let is_high_enough = limit.least.is_none_or(|least| value >= least);
        lines.push(Line {
            name: name.to_string(),
            value,
            limit: match (limit.most, limit.least) {
                (Some(most), None) => format!("at most {}", shown(most)),
                (None, Some(least)) => format!("at least {}", shown(least)),
                _ => return Err(format!("{scenario}.{name} needs 'most' or 'least'").into()),
            },
            meaning: limit.meaning,
            verdict: match (is_low_enough && is_high_enough, full.remove(name)) {
                (true, _) => Verdict::Met,
                (false, Some(reason)) => Verdict::MachineLimit(reason),
                (false, None) => Verdict::Missed,
            },
        });
    }
    if let Some(name) = limits.keys().next() {
        return Err(format!("{scenario}.{name} was never measured").into());
    }
    Ok(Section {
        scenario: scenario.to_string(),
        lines,
        notes: findings.notes,
    })
}

impl Section {
    pub fn is_met(&self) -> bool {
        self.lines.iter().all(|line| line.verdict != Verdict::Missed)
    }

    pub fn print(&self) {
        for line in &self.lines {
            let verdict = match &line.verdict {
                Verdict::Met => "met   ",
                Verdict::Missed => "MISSED",
                Verdict::MachineLimit(_) => "FULL  ",
            };
            println!("  {verdict} {}: {} ({})", line.name, shown(line.value), line.limit);
        }
        for note in &self.notes {
            println!("         {note}");
        }
    }
}

fn page(results: &Results) -> String {
    let mut out = format!(
        "# Measured results\n\nWritten by `oak-bench`, which only drives the released programs. \
         The limits are in `crates/oaktree-bench/limits.toml`.\n\n\
         Machine: {}. Every server, client and disk shared this one machine.\n",
        results.machine
    );
    let missed = results.sections.iter().flat_map(|section| &section.lines);
    let missed = missed.filter(|line| line.verdict == Verdict::Missed).count();
    let summary = match missed {
        0 => "Every limit was met.".to_string(),
        count => format!("{count} limits were missed; see below."),
    };
    let _ = write!(out, "\n{summary}\n");
    for section in &results.sections {
        let _ = write!(
            out,
            "\n## {}\n\n| Measure | Result | Limit | Met |\n|---|---|---|---|\n",
            section.scenario
        );
        for line in &section.lines {
            let met = match &line.verdict {
                Verdict::Met => "yes".to_string(),
                Verdict::Missed => "**no**".to_string(),
                Verdict::MachineLimit(reason) => format!("not decided: {reason}"),
            };
            let (value, limit) = (shown(line.value), &line.limit);
            let _ = writeln!(out, "| {} (`{}`) | {value} | {limit} | {met} |", line.meaning, line.name);
        }
        out.push('\n');
        for note in &section.notes {
            let _ = writeln!(out, "- {note}");
        }
    }
    out
}

pub fn save(dir: &Path, fresh: Section) -> Any<()> {
    let path = dir.join("results.json");
    let before = fs::read(&path).ok().and_then(|text| serde_json::from_slice::<Results>(&text).ok());
    let mut sections = before.map(|results| results.sections).unwrap_or_default();
    sections.retain(|section| section.scenario != fresh.scenario);
    sections.push(fresh);
    sections.sort_by(|one, two| one.scenario.cmp(&two.scenario));
    let results = Results {
        machine: machine::describe(),
        sections,
    };
    fs::write(&path, serde_json::to_vec_pretty(&results)?)?;
    fs::write(dir.join("RESULTS.md"), page(&results))?;
    Ok(())
}
