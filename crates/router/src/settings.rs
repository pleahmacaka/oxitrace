// ported from: settings/RouterSettings.java

use crate::maze::ExpansionCostFactor;

#[derive(Clone, Debug)]
pub struct RouterSettings {
    pub trace_costs: Vec<ExpansionCostFactor>,
    pub vias_allowed: bool,
    pub via_costs: i32,
    pub plane_via_costs: i32,
    pub priority_via_costs: i32,
    pub bend_costs: Vec<f64>,
    pub layer_active: Vec<bool>,
    pub automatic_neckdown: bool,
    pub neck_width_um: f64,
    pub via_in_pad: bool,
    pub via_touching_pad: bool,
    pub fanout_via_pad_gap: Option<f64>,
    pub via_centre_of_gravity: Option<bool>,
    pub smd_net_via_cost_factor: Option<f64>,
    pub start_ripup_costs: Option<i32>,
    pub fanout_min_escape_length_mm: Option<f64>,
    pub fanout_max_escape_length_mm: Option<f64>,
}

impl RouterSettings {
    pub fn bend_cost(&self, layer: usize) -> f64 {
        self.bend_costs.get(layer).copied().unwrap_or(0.0)
    }

    pub fn layer_active(&self, layer: usize) -> bool {
        self.layer_active.get(layer).copied().unwrap_or(false)
    }

    pub fn start_ripup_costs(&self) -> i32 {
        self.start_ripup_costs.unwrap_or(1)
    }

    pub fn fanout_min_escape_length_um(&self) -> f64 {
        self.fanout_min_escape_length_mm
            .map_or(500.0, |mm| mm * 1000.0)
    }

    pub fn fanout_max_escape_length_um(&self) -> f64 {
        self.fanout_max_escape_length_mm
            .map_or(3000.0, |mm| mm * 1000.0)
    }

    pub fn neck_width_um(&self) -> f64 {
        if self.neck_width_um > 0.0 {
            self.neck_width_um
        } else {
            0.0
        }
    }
}
