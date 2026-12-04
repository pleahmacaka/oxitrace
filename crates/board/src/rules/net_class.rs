// ported from: rules/NetClass.java

use super::default_item_clearance_classes::DefaultItemClearanceClasses;
use super::net_length_constraint::NetLengthConstraint;
use super::net_meander_constraint::NetMeanderConstraint;
use crate::structure::LayerStructure;

#[derive(Clone, Debug, PartialEq)]
pub struct NetClass {
    trace_half_width_arr: Vec<i32>,
    active_routing_layer_arr: Vec<bool>,
    pub default_item_clearance_classes: DefaultItemClearanceClasses,
    pub is_ignored_by_autorouter: bool,
    pub is_routed_first: bool,
    name: String,
    via_rule: Option<usize>,
    trace_clearance_class: i32,
    shove_fixed: bool,
    pull_tight: bool,
    ignore_cycles_with_areas: bool,
    minimum_trace_length: f64,
    maximum_trace_length: f64,
    meander_constraint: NetMeanderConstraint,
}

impl NetClass {
    pub fn new(
        name: String,
        layer_structure: &LayerStructure,
        ignored_by_autorouter: bool,
    ) -> NetClass {
        NetClass {
            trace_half_width_arr: vec![0; layer_structure.layers.len()],
            active_routing_layer_arr: layer_structure.layers.iter().map(|l| l.is_signal).collect(),
            default_item_clearance_classes: DefaultItemClearanceClasses::default(),
            is_ignored_by_autorouter: ignored_by_autorouter,
            is_routed_first: false,
            name,
            via_rule: None,
            trace_clearance_class: 0,
            shove_fixed: false,
            pull_tight: true,
            ignore_cycles_with_areas: false,
            minimum_trace_length: 0.0,
            maximum_trace_length: 0.0,
            meander_constraint: NetMeanderConstraint::UNCONSTRAINED,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_name(&mut self, name: String) {
        self.name = name;
    }

    pub fn set_trace_half_width(&mut self, value: i32) {
        self.trace_half_width_arr.fill(value);
    }

    pub fn set_trace_half_width_on_layer(&mut self, layer: usize, value: i32) {
        self.trace_half_width_arr[layer] = value;
    }

    pub fn set_trace_half_width_on_inner(&mut self, value: i32) {
        for i in 1..self.trace_half_width_arr.len().saturating_sub(1) {
            self.trace_half_width_arr[i] = value;
        }
    }

    pub fn layer_count(&self) -> usize {
        self.trace_half_width_arr.len()
    }

    pub fn trace_half_width(&self, layer: i32) -> i32 {
        usize::try_from(layer)
            .ok()
            .and_then(|l| self.trace_half_width_arr.get(l))
            .copied()
            .unwrap_or(0)
    }

    pub fn copy_settings_from(&mut self, other: &NetClass) {
        let n = other
            .trace_half_width_arr
            .len()
            .min(self.trace_half_width_arr.len());
        self.trace_half_width_arr[..n].copy_from_slice(&other.trace_half_width_arr[..n]);

        let n = other
            .active_routing_layer_arr
            .len()
            .min(self.active_routing_layer_arr.len());
        self.active_routing_layer_arr[..n].copy_from_slice(&other.active_routing_layer_arr[..n]);

        self.default_item_clearance_classes = other.default_item_clearance_classes.clone();
        self.is_ignored_by_autorouter = other.is_ignored_by_autorouter;
        self.is_routed_first = other.is_routed_first;
        self.via_rule = other.via_rule;
        self.trace_clearance_class = other.trace_clearance_class;
        self.shove_fixed = other.shove_fixed;
        self.pull_tight = other.pull_tight;
        self.ignore_cycles_with_areas = other.ignore_cycles_with_areas;
        self.minimum_trace_length = other.minimum_trace_length;
        self.maximum_trace_length = other.maximum_trace_length;
        self.meander_constraint = other.meander_constraint;
    }

    pub fn trace_clearance_class(&self) -> i32 {
        self.trace_clearance_class
    }

    pub fn set_trace_clearance_class(&mut self, clearance_class: i32) {
        self.trace_clearance_class = clearance_class;
    }

    pub fn via_rule(&self) -> Option<usize> {
        self.via_rule
    }

    pub fn set_via_rule(&mut self, via_rule: Option<usize>) {
        self.via_rule = via_rule;
    }

    pub fn is_shove_fixed(&self) -> bool {
        self.shove_fixed
    }

    pub fn set_shove_fixed(&mut self, value: bool) {
        self.shove_fixed = value;
    }

    pub fn pull_tight(&self) -> bool {
        self.pull_tight
    }

    pub fn set_pull_tight(&mut self, value: bool) {
        self.pull_tight = value;
    }

    pub fn ignore_cycles_with_areas(&self) -> bool {
        self.ignore_cycles_with_areas
    }

    pub fn set_ignore_cycles_with_areas(&mut self, value: bool) {
        self.ignore_cycles_with_areas = value;
    }

    pub fn minimum_trace_length(&self) -> f64 {
        self.minimum_trace_length
    }

    pub fn set_minimum_trace_length(&mut self, value: f64) {
        self.minimum_trace_length = value;
    }

    pub fn maximum_trace_length(&self) -> f64 {
        self.maximum_trace_length
    }

    pub fn set_maximum_trace_length(&mut self, value: f64) {
        self.maximum_trace_length = value;
    }

    pub fn length_constraint(&self) -> NetLengthConstraint {
        NetLengthConstraint::new(self.minimum_trace_length, self.maximum_trace_length)
    }

    pub fn set_length_constraint(&mut self, constraint: Option<NetLengthConstraint>) {
        let c = constraint.unwrap_or(NetLengthConstraint::UNCONSTRAINED);
        self.minimum_trace_length = c.min_length;
        self.maximum_trace_length = c.max_length;
    }

    pub fn meander_constraint(&self) -> NetMeanderConstraint {
        self.meander_constraint
    }

    pub fn set_meander_constraint(&mut self, constraint: Option<NetMeanderConstraint>) {
        self.meander_constraint = constraint.unwrap_or(NetMeanderConstraint::UNCONSTRAINED);
    }

    pub fn has_meander_constraint(&self) -> bool {
        self.meander_constraint.is_constrained()
    }

    pub fn is_active_routing_layer(&self, layer: i32) -> bool {
        usize::try_from(layer)
            .ok()
            .and_then(|l| self.active_routing_layer_arr.get(l))
            .copied()
            .unwrap_or(false)
    }

    pub fn set_active_routing_layer(&mut self, layer: i32, active: bool) {
        if let Some(slot) = usize::try_from(layer)
            .ok()
            .and_then(|l| self.active_routing_layer_arr.get_mut(l))
        {
            *slot = active;
        }
    }

    pub fn set_all_layers_active(&mut self, value: bool) {
        self.active_routing_layer_arr.fill(value);
    }

    pub fn set_all_inner_layers_active(&mut self, value: bool) {
        for i in 1..self.trace_half_width_arr.len().saturating_sub(1) {
            self.active_routing_layer_arr[i] = value;
        }
    }

    pub fn trace_width_is_layer_dependent(&self, layer_structure: &LayerStructure) -> bool {
        let compare = self.trace_half_width_arr[0];

        (1..self.trace_half_width_arr.len())
            .any(|i| layer_structure.layers[i].is_signal && self.trace_half_width_arr[i] != compare)
    }

    pub fn trace_width_is_inner_layer_dependent(&self, layer_structure: &LayerStructure) -> bool {
        let n = self.trace_half_width_arr.len();

        if n <= 3 {
            return false;
        }

        let mut first_inner = 1;

        while first_inner < n - 1 && !layer_structure.layers[first_inner].is_signal {
            first_inner += 1;
        }

        if first_inner >= n - 1 {
            return false;
        }

        let compare = self.trace_half_width_arr[first_inner];

        (first_inner + 1..n - 1)
            .any(|i| layer_structure.layers[i].is_signal && self.trace_half_width_arr[i] != compare)
    }
}
