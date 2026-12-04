// ported from: autoroute/ItemRouteResult.java

use std::cmp::Ordering;

#[derive(Clone, Debug)]
pub struct ItemRouteResult {
    item_id: i32,
    improvement_percentage: f32,
    via_count_before: i32,
    via_count_after: i32,
    trace_length_before: f64,
    trace_length_after: f64,
    incomplete_count_before: i32,
    incomplete_count_after: i32,
    improved: bool,
}

impl ItemRouteResult {
    pub fn unrouted(item_id: i32) -> ItemRouteResult {
        let mut result = ItemRouteResult::new(item_id, 0, 0, 0.0, 0.0, 0, 1);
        result.improved = false;

        result
    }

    pub fn new(
        item_id: i32,
        via_count_before: i32,
        via_count_after: i32,
        trace_length_before: f64,
        trace_length_after: f64,
        incomplete_count_before: i32,
        incomplete_count_after: i32,
    ) -> ItemRouteResult {
        let improved = match incomplete_count_after.cmp(&incomplete_count_before) {
            Ordering::Less => true,
            Ordering::Greater => false,
            Ordering::Equal => match via_count_after.cmp(&via_count_before) {
                Ordering::Less => true,
                Ordering::Greater => false,
                Ordering::Equal => trace_length_after < trace_length_before,
            },
        };

        let improvement_percentage = if via_count_before != 0 && trace_length_before != 0.0 {
            (1.0 - ((via_count_after as f64 / via_count_before as f64)
                + (trace_length_after / trace_length_before))
                / 2.0) as f32
        } else {
            0.0
        };

        ItemRouteResult {
            item_id,
            improvement_percentage,
            via_count_before,
            via_count_after,
            trace_length_before,
            trace_length_after,
            incomplete_count_before,
            incomplete_count_after,
            improved,
        }
    }

    pub fn compare_to(&self, other: &ItemRouteResult) -> i32 {
        if self.incomplete_count_after != other.incomplete_count_after {
            return if self.incomplete_count_after < other.incomplete_count_after {
                -1
            } else {
                1
            };
        }

        if self.via_count_after != other.via_count_after {
            return if self.via_count_after < other.via_count_after {
                -1
            } else {
                1
            };
        }

        if self.trace_length_after < other.trace_length_after {
            return -1;
        }

        if self.trace_length_after > other.trace_length_after {
            return 1;
        }

        match self.item_id.cmp(&other.item_id) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        }
    }

    pub fn improved_over(&self, other: &ItemRouteResult) -> bool {
        self.compare_to(other) < 0
    }

    pub fn item_id(&self) -> i32 {
        self.item_id
    }

    pub fn improved(&self) -> bool {
        self.improved
    }

    pub fn improvement_percentage(&self) -> f32 {
        self.improvement_percentage
    }

    pub fn via_count(&self) -> i32 {
        self.via_count_after
    }

    pub fn trace_length(&self) -> f64 {
        self.trace_length_after
    }

    pub fn incomplete_count(&self) -> i32 {
        self.incomplete_count_after
    }

    pub fn via_count_reduced(&self) -> i32 {
        self.via_count_before - self.via_count_after
    }

    pub fn length_reduced(&self) -> f64 {
        self.trace_length_before - self.trace_length_after
    }

    pub fn update_improved(&mut self, improved: bool) {
        self.improved = improved;
    }

    pub fn incomplete_count_before(&self) -> i32 {
        self.incomplete_count_before
    }
}
