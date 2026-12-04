// ported from: datastructures/TimeLimit.java, datastructures/Stoppable.java

use std::time::Instant;

pub trait RouteBudget {
    fn is_stop_requested(&mut self) -> bool;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Unlimited;

impl RouteBudget for Unlimited {
    fn is_stop_requested(&mut self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TimeLimit {
    time_stamp: Instant,
    time_limit: i32,
}

impl TimeLimit {
    pub fn new(milli_seconds: i32) -> TimeLimit {
        TimeLimit {
            time_stamp: Instant::now(),
            time_limit: milli_seconds,
        }
    }

    pub fn limit_exceeded(&self) -> bool {
        self.time_stamp.elapsed().as_millis() as i64 > i64::from(self.time_limit)
    }

    pub fn multiply(&mut self, factor: f64) {
        if factor <= 0.0 {
            return;
        }

        let new_limit = (factor * f64::from(self.time_limit)).min(f64::from(i32::MAX));
        self.time_limit = new_limit as i32;
    }
}

impl RouteBudget for TimeLimit {
    fn is_stop_requested(&mut self) -> bool {
        self.limit_exceeded()
    }
}
