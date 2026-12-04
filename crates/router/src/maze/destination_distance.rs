// ported from: autoroute/maze/DestinationDistance.java

use oxitrace_geometry::{FloatPoint, IntBox};

use super::autoroute_control::ExpansionCostFactor;

#[derive(Clone, Debug)]
pub struct DestinationDistance {
    trace_costs: Vec<ExpansionCostFactor>,
    layer_count: usize,
    active_layer_count: usize,
    min_cheap_via_cost: f64,
    min_component_side_trace_cost: f64,
    min_solder_side_trace_cost: f64,
    min_component_inner_trace_cost: f64,
    min_solder_inner_trace_cost: f64,
    min_component_solder_inner_trace_cost: f64,
    min_normal_via_cost: f64,
    component_side_box: IntBox,
    solder_side_box: IntBox,
    inner_side_box: IntBox,
    box_is_empty: bool,
    component_side_box_is_empty: bool,
    solder_side_box_is_empty: bool,
    inner_side_box_is_empty: bool,
}

#[derive(Clone, Copy, Debug)]
struct LowerBound {
    cost: f64,
    via_count: i32,
}

impl LowerBound {
    fn new() -> LowerBound {
        LowerBound {
            cost: f64::from(i32::MAX),
            via_count: 0,
        }
    }

    fn assign(&mut self, candidate: f64, vias: i32) {
        self.cost = candidate;
        self.via_count = vias;
    }

    fn consider(&mut self, candidate: f64, vias: i32) {
        if candidate < self.cost {
            self.assign(candidate, vias);
        }
    }
}

fn min_max(cost: ExpansionCostFactor) -> (f64, f64) {
    if cost.horizontal < cost.vertical {
        (cost.horizontal, cost.vertical)
    } else {
        (cost.vertical, cost.horizontal)
    }
}

fn axis_delta(low: i32, high: i32, other_low: i32, other_high: i32) -> f64 {
    if low > other_high {
        f64::from(low.wrapping_sub(other_high))
    } else if high < other_low {
        f64::from(other_low.wrapping_sub(high))
    } else {
        0.0
    }
}

fn deltas(b: &IntBox, other: &IntBox) -> (f64, f64) {
    let dx = axis_delta(b.ll.x, b.ur.x, other.ll.x, other.ur.x);
    let dy = axis_delta(b.ll.y, b.ur.y, other.ll.y, other.ur.y);

    if dx > dy { (dx, dy) } else { (dy, dx) }
}

impl DestinationDistance {
    pub fn new(
        trace_costs: &[ExpansionCostFactor],
        layer_active: &[bool],
        min_normal_via_cost: f64,
        min_cheap_via_cost: f64,
    ) -> DestinationDistance {
        let layer_count = layer_active.len();
        let active_layer_count = layer_active.iter().filter(|&&a| a).count();
        let mut min_component_side_trace_cost = 0.0;
        let mut max_component_side_trace_cost = 0.0;
        let mut min_solder_side_trace_cost = 0.0;
        let mut max_solder_side_trace_cost = 0.0;

        if layer_active[0] {
            (min_component_side_trace_cost, max_component_side_trace_cost) =
                min_max(trace_costs[0]);
        }

        if layer_active[layer_count - 1] {
            (min_solder_side_trace_cost, max_solder_side_trace_cost) =
                min_max(trace_costs[layer_count - 1]);
        }

        let mut max_inner_side_trace_cost =
            f64::min(max_component_side_trace_cost, max_solder_side_trace_cost);

        for ind in 1..layer_count.saturating_sub(1) {
            if !layer_active[ind] {
                continue;
            }

            let current_max_cost = trace_costs[ind].horizontal.max(trace_costs[ind].vertical);
            max_inner_side_trace_cost = max_inner_side_trace_cost.min(current_max_cost);
        }

        let min_component_inner_trace_cost =
            min_component_side_trace_cost.min(max_inner_side_trace_cost);
        let min_solder_inner_trace_cost = min_solder_side_trace_cost.min(max_inner_side_trace_cost);

        DestinationDistance {
            trace_costs: trace_costs.to_vec(),
            layer_count,
            active_layer_count,
            min_cheap_via_cost,
            min_component_side_trace_cost,
            min_solder_side_trace_cost,
            min_component_inner_trace_cost,
            min_solder_inner_trace_cost,
            min_component_solder_inner_trace_cost: min_component_inner_trace_cost
                .min(min_solder_inner_trace_cost),
            min_normal_via_cost,
            component_side_box: IntBox::EMPTY,
            solder_side_box: IntBox::EMPTY,
            inner_side_box: IntBox::EMPTY,
            box_is_empty: true,
            component_side_box_is_empty: true,
            solder_side_box_is_empty: true,
            inner_side_box_is_empty: true,
        }
    }

    pub fn join(&mut self, b: &IntBox, layer: i32) {
        if layer == 0 {
            self.component_side_box = self.component_side_box.union(b);
            self.component_side_box_is_empty = false;
        } else if layer as usize == self.layer_count - 1 {
            self.solder_side_box = self.solder_side_box.union(b);
            self.solder_side_box_is_empty = false;
        } else {
            self.inner_side_box = self.inner_side_box.union(b);
            self.inner_side_box_is_empty = false;
        }

        self.box_is_empty = false;
    }

    pub fn calculate(&self, point: FloatPoint, layer: i32) -> f64 {
        self.calculate_box(&point.bounding_box(), layer)
    }

    pub fn calculate_with_prepaid_via(&self, point: FloatPoint, layer: i32) -> f64 {
        let bound = self.lower_bound(&point.bounding_box(), layer);

        if bound.via_count <= 0 {
            return bound.cost;
        }

        f64::max(0.0, bound.cost - self.min_normal_via_cost)
    }

    pub fn calculate_box(&self, b: &IntBox, layer: i32) -> f64 {
        self.lower_bound(b, layer).cost
    }

    pub fn calculate_cheap_distance(&self, b: &IntBox, layer: i32) -> f64 {
        let mut cheap = self.clone();
        cheap.min_normal_via_cost = self.min_cheap_via_cost;

        cheap.calculate_box(b, layer)
    }

    fn consider_inactive_inner_plane(
        &self,
        result: &mut LowerBound,
        max_delta: f64,
        min_delta: f64,
    ) {
        if !self.inner_side_box_is_empty {
            result.consider(
                max_delta
                    + min_delta * self.min_component_solder_inner_trace_cost
                    + self.min_normal_via_cost,
                1,
            );
        }
    }

    fn lower_bound(&self, b: &IntBox, layer: i32) -> LowerBound {
        let mut result = LowerBound::new();

        if self.box_is_empty {
            return result;
        }

        let (component_max, component_min) = deltas(b, &self.component_side_box);
        let (solder_max, solder_min) = deltas(b, &self.solder_side_box);
        let (inner_max, inner_min) = deltas(b, &self.inner_side_box);
        let via = self.min_normal_via_cost;
        let min_component = self.min_component_side_trace_cost;
        let min_solder = self.min_solder_side_trace_cost;
        let layer_index = layer as usize;

        if layer == 0 {
            if !self.component_side_box_is_empty {
                let cost = self.trace_costs[0];
                result.assign(
                    b.weighted_distance(&self.component_side_box, cost.horizontal, cost.vertical),
                    0,
                );
            }

            if self.active_layer_count <= 1 {
                return result;
            }

            let tmp = if min_solder < min_component {
                min_solder * solder_max + min_component * solder_min + via
            } else {
                min_component * solder_max + min_solder * solder_min + via
            };
            result.consider(tmp, 1);
            result.consider(
                component_max + component_min * self.min_component_inner_trace_cost + 2.0 * via,
                2,
            );

            if self.active_layer_count == 2 {
                self.consider_inactive_inner_plane(&mut result, inner_max, inner_min);

                return result;
            }

            result.consider(
                inner_max + inner_min * self.min_component_inner_trace_cost + via,
                1,
            );
            result.consider(
                solder_max + self.min_component_solder_inner_trace_cost * solder_min + 2.0 * via,
                2,
            );
            result.consider(component_max + component_min + 2.0 * via, 2);

            if self.active_layer_count == 3 {
                return result;
            }

            result.consider(inner_max + inner_min + 2.0 * via, 2);
            result.consider(solder_max + solder_min + 3.0 * via, 3);

            return result;
        }

        if layer_index == self.layer_count - 1 {
            if !self.solder_side_box_is_empty {
                let cost = self.trace_costs[layer_index];
                result.assign(
                    b.weighted_distance(&self.solder_side_box, cost.horizontal, cost.vertical),
                    0,
                );
            }

            let tmp = if min_component < min_solder {
                min_component * component_max + min_solder * component_min + via
            } else {
                min_solder * component_max + min_component * component_min + via
            };
            result.consider(tmp, 1);
            result.consider(
                solder_max + solder_min * self.min_solder_inner_trace_cost + 2.0 * via,
                2,
            );

            if self.active_layer_count <= 2 {
                self.consider_inactive_inner_plane(&mut result, inner_max, inner_min);

                return result;
            }

            result.consider(
                inner_min * self.min_solder_inner_trace_cost + inner_max + via,
                1,
            );
            result.consider(
                component_max
                    + self.min_component_solder_inner_trace_cost * component_min
                    + 2.0 * via,
                2,
            );
            result.consider(solder_max + solder_min + 2.0 * via, 2);

            if self.active_layer_count == 3 {
                return result;
            }

            result.consider(inner_max + inner_min + 2.0 * via, 2);
            result.consider(component_max + component_min + 3.0 * via, 3);

            return result;
        }

        if !self.inner_side_box_is_empty {
            let cost = self.trace_costs[layer_index];
            result.assign(
                b.weighted_distance(&self.inner_side_box, cost.horizontal, cost.vertical),
                0,
            );
        }

        result.consider(inner_max + inner_min + via, 1);
        result.consider(
            component_max + component_min * self.min_component_inner_trace_cost + via,
            1,
        );
        result.consider(
            solder_max + solder_min * self.min_solder_inner_trace_cost + via,
            1,
        );
        result.consider(component_max + component_min + 2.0 * via, 2);
        result.consider(solder_max + solder_min + 2.0 * via, 2);

        result
    }
}
