use oaktree_testing::Any;
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

#[derive(Default)]
pub struct Outcome {
    took: Vec<Duration>,
    pub failed: usize,
    pub errors: Vec<String>,
    pub lasted: Duration,
}

const ERRORS_KEPT: usize = 5;

impl Outcome {
    pub fn note(&mut self, result: Any<()>, took: Duration) {
        match result {
            Ok(()) => self.took.push(took),
            Err(error) => {
                self.failed += 1;
                if self.errors.len() < ERRORS_KEPT {
                    self.errors.push(error.to_string());
                }
            }
        }
    }

    fn add(&mut self, other: Self) {
        self.took.extend(other.took);
        self.failed += other.failed;
        self.errors.extend(other.errors);
        self.errors.truncate(ERRORS_KEPT);
        self.lasted = self.lasted.max(other.lasted);
    }

    pub fn done(&self) -> usize {
        self.took.len()
    }

    pub fn per_second(&self) -> f64 {
        self.done() as f64 / self.lasted.as_secs_f64().max(1e-9)
    }

    pub fn at_ms(&mut self, share: f64) -> f64 {
        self.took.sort_unstable();
        let last = self.took.len().saturating_sub(1);
        let place = (self.took.len() as f64 * share).ceil() as usize;
        let found = self.took.get(place.saturating_sub(1).min(last));
        found.map_or(f64::INFINITY, |took| took.as_secs_f64() * 1000.0)
    }
}

pub trait Lane: Send + 'static {
    fn step(&mut self) -> impl Future<Output = Any<()>> + Send;
}

async fn gather(mut lanes: JoinSet<Outcome>) -> Any<Outcome> {
    let mut all = Outcome::default();
    while let Some(lane) = lanes.join_next().await {
        all.add(lane?);
    }
    Ok(all)
}

pub async fn at_rate<L: Lane>(lanes: Vec<L>, per_second: f64, steps: usize) -> Any<Outcome> {
    let apart = Duration::from_secs_f64(1.0 / per_second);
    let round = apart * u32::try_from(lanes.len())?;
    let start = Instant::now() + Duration::from_millis(100);
    let mut working = JoinSet::new();
    for (number, mut lane) in (0u32..).zip(lanes) {
        working.spawn(async move {
            let mut own = Outcome::default();
            let mut due = start + apart * number;
            for _ in 0..steps {
                tokio::time::sleep_until(due.into()).await;
                let result = lane.step().await;
                own.note(result, due.elapsed());
                due += round;
            }
            own.lasted = start.elapsed();
            own
        });
    }
    gather(working).await
}

pub fn lasting(seconds: usize) -> Any<impl Fn() -> bool + Clone + Send + 'static> {
    let (start, time) = (Instant::now(), Duration::from_secs(u64::try_from(seconds)?));
    Ok(move || start.elapsed() < time)
}

pub async fn flat_out<L: Lane>(
    lanes: Vec<L>,
    goes_on: impl Fn() -> bool + Clone + Send + 'static,
) -> Any<Outcome> {
    let start = Instant::now();
    let mut working = JoinSet::new();
    for mut lane in lanes {
        let goes_on = goes_on.clone();
        working.spawn(async move {
            let mut own = Outcome::default();
            while goes_on() {
                let began = Instant::now();
                let result = lane.step().await;
                own.note(result, began.elapsed());
            }
            own.lasted = start.elapsed();
            own
        });
    }
    gather(working).await
}
