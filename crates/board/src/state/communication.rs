// ported from: board/state/Communication.java

use crate::state::BoardObservers;
use crate::structure::Unit;

#[derive(Clone, Debug)]
pub struct Communication {
    pub unit: Unit,
    pub resolution: i32,
    pub host_cad: Option<String>,
    pub host_version: Option<String>,
    pub dsn_scale_factor: Option<f64>,
    pub observers: BoardObservers,
}

impl Default for Communication {
    fn default() -> Self {
        Communication {
            unit: Unit::Mil,
            resolution: 1,
            host_cad: None,
            host_version: None,
            dsn_scale_factor: Some(1.0),
            observers: BoardObservers::default(),
        }
    }
}

impl Communication {
    pub fn host_cad_exists(&self) -> bool {
        self.host_cad.is_some()
    }

    pub fn physical_to_board(&self, value: f64, unit: Unit) -> f64 {
        value * self.resolution_in(unit)
    }

    pub fn resolution_in(&self, unit: Unit) -> f64 {
        match self.dsn_scale_factor {
            Some(scale_factor) => Unit::scale(scale_factor, unit, self.unit),
            None => Unit::scale(f64::from(self.resolution), unit, self.unit),
        }
    }
}
