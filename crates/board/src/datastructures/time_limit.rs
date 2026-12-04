// ported from: datastructures/TimeLimit.java

use std::cell::Cell;
use std::time::Instant;

pub trait TimeBudget {
    fn limit_exceeded(&self) -> bool;

    fn multiply(&self, factor: f64);
}

#[derive(Debug)]
pub struct TimeLimit {
    time_stamp: Instant,
    time_limit: Cell<i32>,
}

impl TimeLimit {
    pub fn new(milli_seconds: i32) -> TimeLimit {
        TimeLimit {
            time_stamp: Instant::now(),
            time_limit: Cell::new(milli_seconds),
        }
    }
}

impl TimeBudget for TimeLimit {
    fn limit_exceeded(&self) -> bool {
        self.time_stamp.elapsed().as_millis() > self.time_limit.get().max(0) as u128
    }

    fn multiply(&self, factor: f64) {
        multiply_limit(&self.time_limit, factor);
    }
}

#[derive(Debug)]
pub struct WorkLimit {
    work_done: Cell<i64>,
    work_limit: Cell<i32>,
}

impl WorkLimit {
    pub fn new(work_units: i32) -> WorkLimit {
        WorkLimit {
            work_done: Cell::new(0),
            work_limit: Cell::new(work_units),
        }
    }
}

impl TimeBudget for WorkLimit {
    fn limit_exceeded(&self) -> bool {
        let done = self.work_done.get() + 1;
        self.work_done.set(done);

        done > i64::from(self.work_limit.get())
    }

    fn multiply(&self, factor: f64) {
        multiply_limit(&self.work_limit, factor);
    }
}

fn multiply_limit(limit: &Cell<i32>, factor: f64) {
    if factor <= 0.0 {
        return;
    }

    limit.set((factor * f64::from(limit.get())).min(f64::from(i32::MAX)) as i32);
}
