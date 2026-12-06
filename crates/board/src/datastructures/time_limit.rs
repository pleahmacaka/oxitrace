// ported from: datastructures/TimeLimit.java

use std::sync::atomic::{AtomicI32, AtomicI64, Ordering};
use std::time::Instant;

pub trait TimeBudget: Send + Sync {
    fn limit_exceeded(&self) -> bool;

    fn multiply(&self, factor: f64);
}

#[derive(Debug)]
pub struct TimeLimit {
    time_stamp: Instant,
    time_limit: AtomicI32,
}

impl TimeLimit {
    pub fn new(milli_seconds: i32) -> TimeLimit {
        TimeLimit {
            time_stamp: Instant::now(),
            time_limit: AtomicI32::new(milli_seconds),
        }
    }
}

impl TimeBudget for TimeLimit {
    fn limit_exceeded(&self) -> bool {
        self.time_stamp.elapsed().as_millis()
            > self.time_limit.load(Ordering::Relaxed).max(0) as u128
    }

    fn multiply(&self, factor: f64) {
        multiply_limit(&self.time_limit, factor);
    }
}

#[derive(Debug)]
pub struct WorkLimit {
    work_done: AtomicI64,
    work_limit: AtomicI32,
}

impl WorkLimit {
    pub fn new(work_units: i32) -> WorkLimit {
        WorkLimit {
            work_done: AtomicI64::new(0),
            work_limit: AtomicI32::new(work_units),
        }
    }
}

impl TimeBudget for WorkLimit {
    fn limit_exceeded(&self) -> bool {
        let done = self.work_done.fetch_add(1, Ordering::Relaxed) + 1;

        done > i64::from(self.work_limit.load(Ordering::Relaxed))
    }

    fn multiply(&self, factor: f64) {
        multiply_limit(&self.work_limit, factor);
    }
}

fn multiply_limit(limit: &AtomicI32, factor: f64) {
    if factor <= 0.0 {
        return;
    }

    let current = f64::from(limit.load(Ordering::Relaxed));
    limit.store(
        (factor * current).min(f64::from(i32::MAX)) as i32,
        Ordering::Relaxed,
    );
}
