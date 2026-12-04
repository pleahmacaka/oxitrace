// ported from: rules/NetLengthConstraint.java

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NetLengthConstraint {
    pub min_length: f64,
    pub max_length: f64,
}

impl NetLengthConstraint {
    pub const UNCONSTRAINED: NetLengthConstraint = NetLengthConstraint {
        min_length: 0.0,
        max_length: 0.0,
    };

    pub fn new(min_length: f64, max_length: f64) -> NetLengthConstraint {
        NetLengthConstraint {
            min_length,
            max_length,
        }
    }

    pub fn has_min(&self) -> bool {
        self.min_length > 0.0
    }

    pub fn has_max(&self) -> bool {
        self.max_length > 0.0
    }

    pub fn is_constrained(&self) -> bool {
        self.has_min() || self.has_max()
    }

    pub fn target_length(&self) -> f64 {
        match (self.has_min(), self.has_max()) {
            (true, true) => (self.min_length + self.max_length) / 2.0,
            (true, false) => self.min_length,
            (false, true) => self.max_length,
            (false, false) => 0.0,
        }
    }

    pub fn is_satisfied(&self, current_length: f64) -> bool {
        !(self.has_min() && current_length < self.min_length
            || self.has_max() && current_length > self.max_length)
    }
}
