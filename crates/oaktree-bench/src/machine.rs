use oaktree_testing::Any;
use rustix::process::{Pid, Signal, kill_process};
use std::fs;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const KINDS_OF_PROCESSOR: [&str; 2] = ["cpu_core", "cpu_atom"];
const ATTEMPTS_TO_COUNT: u32 = 5;
const TIME_TO_ATTACH: Duration = Duration::from_millis(200);

const SECTOR: f64 = 512.0;

#[derive(Clone, Copy, Default)]
struct Disk {
    written: f64,
    flushes: f64,
    busy_ms: f64,
}

pub struct Watch {
    since: Instant,
    cpu: (f64, f64),
    disks: Vec<(String, Disk)>,
}

#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub cpu: f64,
    pub disk: String,
    pub disk_busy: f64,
    pub written_mb_per_second: f64,
    pub flushes_per_second: f64,
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn numbers(line: &str) -> Vec<f64> {
    line.split_whitespace().filter_map(|word| word.parse().ok()).collect()
}

fn listed(list: &str) -> Vec<usize> {
    let ranges = list.trim().split(',').filter_map(|part| {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        Some(first.parse().ok()?..=last.parse().ok()?)
    });
    ranges.flatten().collect()
}

fn allowed() -> String {
    let status = read("/proc/self/status");
    let list = status.lines().find_map(|line| line.strip_prefix("Cpus_allowed_list:"));
    list.unwrap_or_default().trim().to_string()
}

fn busy_and_all(stat: &str, processors: &[usize]) -> (f64, f64) {
    let times = stat.lines().filter_map(|line| {
        let (number, times) = line.strip_prefix("cpu")?.split_once(' ')?;
        processors.contains(&number.parse().ok()?).then(|| numbers(times))
    });
    times.fold((0.0, 0.0), |(busy, all), times| {
        let sum = times.iter().take(8).sum::<f64>();
        let idle = times.iter().skip(3).take(2).sum::<f64>();
        (busy + sum - idle, all + sum)
    })
}

fn cpu() -> (f64, f64) {
    busy_and_all(&read("/proc/stat"), &listed(&allowed()))
}

pub fn processors() -> String {
    let (own, all) = (allowed(), read("/sys/devices/system/cpu/online"));
    match (listed(&own).len(), listed(&all).len()) {
        (some, every) if some < every => {
            format!("{some} of its {every} processor threads (numbers {own})")
        }
        (_, every) => format!("all {every} processor threads"),
    }
}

fn disks() -> Vec<(String, Disk)> {
    let is_whole = |name: &str| {
        fs::exists(format!("/sys/block/{name}/device")).unwrap_or(false)
    };
    read("/proc/diskstats")
        .lines()
        .filter_map(|line| {
            let name = line.split_whitespace().nth(2)?;
            let all: Vec<&str> = line.split_whitespace().collect();
            let at = |place: usize| all.get(place).and_then(|word| word.parse::<f64>().ok());
            is_whole(name).then(|| {
                let disk = Disk {
                    written: at(9).unwrap_or(0.0) * SECTOR,
                    flushes: at(18).unwrap_or(0.0),
                    busy_ms: at(12).unwrap_or(0.0),
                };
                (name.to_string(), disk)
            })
        })
        .collect()
}

impl Watch {
    pub fn start() -> Self {
        Self {
            since: Instant::now(),
            cpu: cpu(),
            disks: disks(),
        }
    }

    pub fn stop(self) -> Usage {
        let seconds = self.since.elapsed().as_secs_f64();
        let now = cpu();
        let total = (now.1 - self.cpu.1).max(1.0);
        let changed = disks().into_iter().zip(self.disks).map(|((name, now), (_, then))| {
            (name, Disk {
                written: now.written - then.written,
                flushes: now.flushes - then.flushes,
                busy_ms: now.busy_ms - then.busy_ms,
            })
        });
        let (disk, used) = changed
            .max_by(|(_, one), (_, two)| one.written.total_cmp(&two.written))
            .unwrap_or_default();
        Usage {
            cpu: (now.0 - self.cpu.0) / total,
            disk,
            disk_busy: (used.busy_ms / 1000.0 / seconds).min(1.0),
            written_mb_per_second: used.written / 1e6 / seconds,
            flushes_per_second: used.flushes / seconds,
        }
    }
}

impl Usage {
    pub fn cannot_do(&self, times_as_much: f64) -> Option<String> {
        let needed = self.cpu * times_as_much;
        if needed > 1.0 {
            return Some(format!(
                "the limit needs {:.0}% of the CPU it could use, going by the {:.0}% that this run used",
                needed * 100.0,
                self.cpu * 100.0
            ));
        }
        let disk = &self.disk;
        (self.disk_busy > 0.9)
            .then(|| format!("disk {disk} was {:.0}% busy", self.disk_busy * 100.0))
    }

    pub fn describe(&self) -> String {
        format!(
            "CPU {:.0}% busy, disk {} {:.0}% busy with {:.0} MB/s written and {:.0} flushes/s",
            self.cpu * 100.0,
            self.disk,
            self.disk_busy * 100.0,
            self.written_mb_per_second,
            self.flushes_per_second
        )
    }
}

pub fn describe() -> String {
    let info = read("/proc/cpuinfo");
    let model = info.lines().find_map(|line| line.strip_prefix("model name")).unwrap_or_default();
    let count = listed(&read("/sys/devices/system/cpu/online")).len();
    let memory = numbers(read("/proc/meminfo").lines().next().unwrap_or_default());
    let gigabytes = memory.first().unwrap_or(&0.0) / (1024.0 * 1024.0);
    let disks: Vec<String> = disks()
        .into_iter()
        .map(|(name, _)| read(&format!("/sys/block/{name}/device/model")).trim().to_string())
        .filter(|model| !model.is_empty())
        .collect();
    format!(
        "{} ({count} threads), {gigabytes:.0} GB memory, disks: {}, Linux {}",
        model.trim_start_matches([' ', '\t', ':']),
        disks.join(" and "),
        read("/proc/sys/kernel/osrelease").trim()
    )
}

fn cpu_seconds(process: u32) -> f64 {
    const TICKS_PER_SECOND: f64 = 100.0;
    let stat = read(&format!("/proc/{process}/stat"));
    let after_name = stat.rsplit(')').next().unwrap_or_default();
    let used = |place: usize| after_name.split_whitespace().nth(place).and_then(|word| word.parse::<f64>().ok());
    (used(11).unwrap_or(0.0) + used(12).unwrap_or(0.0)) / TICKS_PER_SECOND
}

pub struct Effort {
    counters: Vec<Child>,
    processes: Vec<u32>,
    cpu: f64,
}

pub struct Spent {
    pub instructions: f64,
    pub cpu_seconds: f64,
}

fn counted(said: &str) -> Option<f64> {
    let each = said.lines().filter_map(|line| line.split(',').next()?.parse::<f64>().ok());
    each.reduce(|all, one| all + one)
}

fn failure(counter: Child, status: &str) -> Any<String> {
    let said = String::from_utf8(counter.wait_with_output()?.stderr)?;
    Ok(format!("'perf' did not count instructions ({status}): {}", said.trim()))
}

fn events() -> Vec<String> {
    let known = KINDS_OF_PROCESSOR.iter().filter(|kind| {
        fs::exists(format!("/sys/bus/event_source/devices/{kind}")).unwrap_or(false)
    });
    let each: Vec<String> = known.map(|kind| format!("{kind}/instructions/u")).collect();
    if each.is_empty() { vec!["instructions:u".to_string()] } else { each }
}

fn counting(event: &str, processes: &str) -> Any<Child> {
    let mut last = String::new();
    for _ in 0..ATTEMPTS_TO_COUNT {
        let mut counter = Command::new("perf")
            .args(["stat", "-e", event, "-x", ",", "--log-fd", "1", "-p", processes])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("this needs the program 'perf': {error}"))?;
        std::thread::sleep(TIME_TO_ATTACH);
        match counter.try_wait()? {
            None => return Ok(counter),
            Some(status) => last = failure(counter, &status.to_string())?,
        }
    }
    Err(last.into())
}

impl Effort {
    pub fn start(processes: impl IntoIterator<Item = u32>) -> Any<Self> {
        let processes: Vec<u32> = processes.into_iter().collect();
        let list: Vec<String> = processes.iter().map(u32::to_string).collect();
        let list = list.join(",");
        let counters = events().iter().map(|event| counting(event, &list)).collect::<Any<_>>()?;
        let cpu = processes.iter().copied().map(cpu_seconds).sum();
        Ok(Self { counters, processes, cpu })
    }

    pub fn stop(self) -> Any<Spent> {
        let cpu = self.processes.iter().copied().map(cpu_seconds).sum::<f64>() - self.cpu;
        let (mut said, mut wrong) = (String::new(), String::new());
        for counter in self.counters {
            let process = Pid::from_raw(i32::try_from(counter.id())?).ok_or("no counter")?;
            kill_process(process, Signal::INT)?;
            let output = counter.wait_with_output()?;
            said.push_str(&String::from_utf8(output.stdout)?);
            wrong.push_str(&String::from_utf8(output.stderr)?);
        }
        let missing = || format!("'perf' did not count instructions: {} {}", said.trim(), wrong.trim());
        Ok(Spent {
            instructions: counted(&said).ok_or_else(missing)?,
            cpu_seconds: cpu,
        })
    }
}

pub fn memory_mb(process: u32) -> f64 {
    let status = read(&format!("/proc/{process}/status"));
    let line = status.lines().find(|line| line.starts_with("VmRSS"));
    line.map(numbers).and_then(|all| all.first().copied()).unwrap_or(0.0) / 1024.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_kinds_of_processor_are_counted_together() {
        let both = "120,,cpu_atom/instructions/u,9,40.00,,\n30,,cpu_core/instructions/u,9,60.00,,\n";
        assert_eq!(counted(both), Some(150.0));
        let one = "<not counted>,,cpu_atom/instructions/u,0,0.00,,\n30,,cpu_core/instructions/u,9,60.00,,\n";
        assert_eq!(counted(one), Some(30.0));
        assert_eq!(counted("<not supported>,,instructions:u,0,100.00,,\n"), None);
    }

    #[test]
    fn only_the_processors_that_may_be_used_are_counted() {
        assert_eq!(listed("0-2,7\n"), [0, 1, 2, 7]);
        let stat = "cpu  9 9 9 9 9 9 9 9\ncpu0 0 0 0 100 0 0 0 0\ncpu1 70 0 10 10 10 0 0 0\nintr 5";
        assert_eq!(busy_and_all(stat, &[1]), (80.0, 100.0));
        assert_eq!(busy_and_all(stat, &[0, 1]), (80.0, 200.0));
    }
}
