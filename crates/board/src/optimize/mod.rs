pub mod shove_check_cache;
pub mod trace_shover;
pub mod trace_tightener;
mod trace_tightener_45;
mod trace_tightener_90;
mod trace_tightener_any_angle;
pub mod via_optimizer;

pub use trace_tightener::{TightenerOptions, TraceParams, TraceTightener};
pub use via_optimizer::ViaMoveHistory;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpansionCostFactor {
    pub horizontal: f64,
    pub vertical: f64,
}

impl ExpansionCostFactor {
    pub fn new(horizontal: f64, vertical: f64) -> ExpansionCostFactor {
        ExpansionCostFactor {
            horizontal,
            vertical,
        }
    }
}
