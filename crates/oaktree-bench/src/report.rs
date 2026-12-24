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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Overall {
    Met,
    Undecided,
    Missed,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Met,
    Missed,
    MachineLimit(String),
}

#[derive(Serialize, Deserialize)]
pub struct Section {
    scenario: String,
    measured: String,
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
    under: BTreeMap<&'static str, Usage>,
    notes: Vec<String>,
}

impl Findings {
    pub fn set(&mut self, name: &'static str, value: f64) {
        self.measured.insert(name, value);
    }

    pub fn set_unless_full(&mut self, name: &'static str, value: f64, usage: &Usage) {
        self.measured.insert(name, value);
        self.under.insert(name, usage.clone());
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

pub fn judge(scenario: &str, findings: Findings, measured: String) -> Any<Section> {
    let mut limits = limits()?.remove(scenario).ok_or("no limits for this scenario")?;
    let mut lines = Vec::new();
    let mut under = findings.under;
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
            verdict: if is_low_enough && is_high_enough {
                Verdict::Met
            } else {
                let more = limit.least.map_or(1.0, |least| least / value);
                let full = under.remove(name).and_then(|usage| usage.cannot_do(more));
                full.map_or(Verdict::Missed, Verdict::MachineLimit)
            },
        });
    }
    if let Some(name) = limits.keys().next() {
        return Err(format!("{scenario}.{name} was never measured").into());
    }
    Ok(Section {
        scenario: scenario.to_string(),
        measured,
        lines,
        notes: findings.notes,
    })
}

impl Section {
    pub fn overall(&self) -> Overall {
        let each = self.lines.iter().map(|line| match line.verdict {
            Verdict::Met => Overall::Met,
            Verdict::MachineLimit(_) => Overall::Undecided,
            Verdict::Missed => Overall::Missed,
        });
        each.max().unwrap_or(Overall::Undecided)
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
        "# Measured results\n\nWritten by `oak-bench`. It starts the released `oak-server`, and runs the \
         released `oak` for clones and checkouts. Landings and reads are sent by the same client code, \
         built into `oak-bench`. \
         The limits are in `crates/oaktree-bench/limits.toml`.\n\n\
         Machine: {}. Every server, client and disk shared this one machine.\n",
        results.machine
    );
    let lines = || results.sections.iter().flat_map(|section| &section.lines);
    let met = lines().filter(|line| line.verdict == Verdict::Met).count();
    let missed = lines().filter(|line| line.verdict == Verdict::Missed).count();
    let undecided = lines().count() - met - missed;
    let _ = write!(
        out,
        "\nLimits met: {met}. Missed: {missed}. Not decided, because this machine is too small to \
         reach the limit: {undecided}.\n"
    );
    for section in &results.sections {
        let _ = write!(
            out,
            "\n## {}\n\nMeasured {}.\n\n| Measure | Result | Limit | Met |\n|---|---|---|---|\n",
            section.scenario, section.measured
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
    fs::create_dir_all(dir)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn shards(three: f64, six: f64, cpu: f64) -> Any<Section> {
        let mut findings = Findings::default();
        for (name, value) in [("three_share", three), ("six_share", six)] {
            findings.set(name, value);
            findings.under.insert(name, Usage {
                cpu,
                ..Usage::default()
            });
        }
        judge("shards", findings, "today".to_string())
    }

    #[test]
    fn a_missed_limit_is_never_shown_as_met() -> Any<()> {
        assert_eq!(shards(0.9, 0.9, 0.9)?.overall(), Overall::Met);
        assert_eq!(shards(0.9, 0.7, 0.6)?.overall(), Overall::Missed);
        let undecided = shards(0.9, 0.4, 0.6)?;
        assert_eq!(undecided.overall(), Overall::Undecided);
        let page = page(&Results {
            machine: "one".to_string(),
            sections: vec![undecided],
        });
        assert!(page.contains("Limits met: 1. Missed: 0."), "{page}");
        assert!(page.contains("not decided: the limit needs 120% of the CPU it could use"), "{page}");
        Ok(())
    }

    #[test]
    fn every_limit_must_be_measured_and_every_measure_needs_a_limit() -> Any<()> {
        assert!(judge("shards", Findings::default(), String::new()).is_err());
        let mut findings = Findings::default();
        findings.set("invented", 1.0);
        assert!(judge("shards", findings, String::new()).is_err());
        assert!(judge("invented", Findings::default(), String::new()).is_err());
        for (scenario, limits) in limits()? {
            for (name, limit) in limits {
                assert!(limit.most.is_some() != limit.least.is_some(), "{scenario}.{name}");
            }
        }
        Ok(())
    }
}
