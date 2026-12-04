// ported from: rules/Net.java

use std::cmp::Ordering;

use super::BoardRules;
use super::net_length_constraint::NetLengthConstraint;
use super::net_meander_constraint::NetMeanderConstraint;
use crate::java_string;

#[derive(Clone, Debug)]
pub struct Net {
    pub name: String,
    pub subnet_number: i32,
    pub net_number: i32,
    contains_plane: bool,
    ignored_by_autorouter: bool,
    net_class: usize,
    length_constraint: Option<NetLengthConstraint>,
    meander_constraint: Option<NetMeanderConstraint>,
}

impl Net {
    pub fn new(
        name: String,
        subnet_number: i32,
        net_number: i32,
        contains_plane: bool,
        net_class: usize,
    ) -> Net {
        Net {
            name,
            subnet_number,
            net_number,
            contains_plane,
            ignored_by_autorouter: false,
            net_class,
            length_constraint: None,
            meander_constraint: None,
        }
    }

    pub fn compare_to(&self, other: &Net) -> Ordering {
        java_string::compare_ignore_case(&self.name, &other.name)
            .then_with(|| java_string::compare(&self.name, &other.name))
            .then(self.subnet_number.cmp(&other.subnet_number))
            .then(self.net_number.cmp(&other.net_number))
    }

    pub fn net_class(&self) -> usize {
        self.net_class
    }

    pub fn set_class(&mut self, net_class: usize) {
        self.net_class = net_class;
    }

    pub fn is_routed_first(&self, rules: &BoardRules) -> bool {
        rules.net_classes.get(self.net_class).is_routed_first
    }

    pub fn is_ignored_by_autorouter(&self) -> bool {
        self.ignored_by_autorouter
    }

    pub fn set_ignored_by_autorouter(&mut self, value: bool) {
        self.ignored_by_autorouter = value;
    }

    pub fn minimum_trace_length(&self, rules: &BoardRules) -> f64 {
        match self.length_constraint {
            Some(c) if c.has_min() => c.min_length,
            _ => rules.net_classes.get(self.net_class).minimum_trace_length(),
        }
    }

    pub fn set_minimum_trace_length(&mut self, value: f64) {
        let current_max = self.length_constraint.map_or(0.0, |c| c.max_length);
        self.length_constraint = Some(NetLengthConstraint::new(value, current_max));
    }

    pub fn maximum_trace_length(&self, rules: &BoardRules) -> f64 {
        match self.length_constraint {
            Some(c) if c.has_max() => c.max_length,
            _ => rules.net_classes.get(self.net_class).maximum_trace_length(),
        }
    }

    pub fn set_maximum_trace_length(&mut self, value: f64) {
        let current_min = self.length_constraint.map_or(0.0, |c| c.min_length);
        self.length_constraint = Some(NetLengthConstraint::new(current_min, value));
    }

    pub fn length_constraint(&self, rules: &BoardRules) -> NetLengthConstraint {
        NetLengthConstraint::new(
            self.minimum_trace_length(rules),
            self.maximum_trace_length(rules),
        )
    }

    pub fn set_length_constraint(&mut self, constraint: Option<NetLengthConstraint>) {
        self.length_constraint = constraint;
    }

    pub fn has_explicit_length_constraint(&self) -> bool {
        self.length_constraint.is_some_and(|c| c.is_constrained())
    }

    pub fn explicit_length_constraint(&self) -> Option<NetLengthConstraint> {
        self.length_constraint
    }

    pub fn meander_constraint(&self, rules: &BoardRules) -> NetMeanderConstraint {
        if let Some(c) = self.meander_constraint
            && c.is_constrained()
        {
            return c;
        }

        let class = rules.net_classes.get(self.net_class);

        if class.has_meander_constraint() {
            return class.meander_constraint();
        }

        rules.meander_constraint_for(Some(self))
    }

    pub fn set_meander_constraint(&mut self, constraint: Option<NetMeanderConstraint>) {
        self.meander_constraint = constraint;
    }

    pub fn has_explicit_meander_constraint(&self) -> bool {
        self.meander_constraint.is_some_and(|c| c.is_constrained())
    }

    pub fn explicit_meander_constraint(&self) -> Option<NetMeanderConstraint> {
        self.meander_constraint
    }

    pub fn set_contains_plane(&mut self, value: bool) {
        self.contains_plane = value;
    }

    pub fn contains_plane(&self) -> bool {
        self.contains_plane
    }
}
