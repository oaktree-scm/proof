use std::fs;
use std::time::Instant;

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

fn cpu() -> (f64, f64) {
    let text = read("/proc/stat");
    let times = numbers(text.lines().next().unwrap_or_default());
    let idle = times.iter().skip(3).take(2).sum::<f64>();
    (times.iter().take(8).sum::<f64>() - idle, times.iter().take(8).sum())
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
                "the limit needs {:.0}% of this machine's CPU, going by the {:.0}% that this run used",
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
    let count = std::thread::available_parallelism().map_or(1, usize::from);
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

pub fn memory_mb(process: u32) -> f64 {
    let status = read(&format!("/proc/{process}/status"));
    let line = status.lines().find(|line| line.starts_with("VmRSS"));
    line.map(numbers).and_then(|all| all.first().copied()).unwrap_or(0.0) / 1024.0
}
