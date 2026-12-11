// ported from: settings/RouterSettings.java, settings/AutorouterSettings.java, settings/FanoutSettings.java, settings/RoutingCostSettings.java, settings/LayerSettings.java, settings/OptimizerSettings.java, settings/OptimizerPatience.java

use oxitrace_board::facade::BasicBoard;

use crate::maze::ExpansionCostFactor;

pub const DEFAULT_COPPER_TO_EDGE_CLEARANCE_UM: f64 = 250.0;

const MIN_BEND_COST: f64 = 0.0;

const MAX_BEND_COST: f64 = 9.9;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerSettings {
    pub routable: Option<bool>,
    pub bend_cost: Option<f64>,
    pub preferred_direction_horizontal: Option<bool>,
    pub preferred_direction_trace_cost: Option<f64>,
    pub undesired_direction_trace_cost: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeLimitMode {
    Wall,
    Count(i32),
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptimizerPatience {
    Balanced,
    Patient,
    Exhaustive,
}

impl OptimizerPatience {
    pub fn default_improvement_threshold(self) -> f32 {
        match self {
            OptimizerPatience::Balanced => 2.5,
            OptimizerPatience::Patient => 0.5,
            OptimizerPatience::Exhaustive => 0.0,
        }
    }

    pub fn default_max_consecutive_failures_pass1(self) -> i32 {
        match self {
            OptimizerPatience::Balanced => 12,
            OptimizerPatience::Patient => 100,
            OptimizerPatience::Exhaustive => 0,
        }
    }

    pub fn default_max_consecutive_failures(self) -> i32 {
        match self {
            OptimizerPatience::Balanced => 50,
            OptimizerPatience::Patient => 250,
            OptimizerPatience::Exhaustive => 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OptimizerSettings {
    pub max_passes: i32,
    pub max_items: i32,
    pub patience: OptimizerPatience,
    pub improvement_threshold: Option<f32>,
    pub enable_preflight_guards: bool,
    pub max_consecutive_failures: Option<i32>,
    pub max_consecutive_failures_pass1: Option<i32>,
    pub additional_ripup_cost_factor_at_start: i32,
    pub keep_increased_ripup_costs: bool,
    pub step_slide_enabled: bool,
    pub trace_ripup_cost_factor: f32,
    pub max_autoroute_passes: i32,
    pub max_threads: usize,
    pub prioritized: bool,
}

impl Default for OptimizerSettings {
    fn default() -> OptimizerSettings {
        OptimizerSettings {
            max_passes: 100,
            max_items: i32::MAX,
            patience: OptimizerPatience::Balanced,
            improvement_threshold: None,
            enable_preflight_guards: true,
            max_consecutive_failures: None,
            max_consecutive_failures_pass1: None,
            additional_ripup_cost_factor_at_start: 10,
            keep_increased_ripup_costs: false,
            step_slide_enabled: true,
            trace_ripup_cost_factor: 0.6,
            max_autoroute_passes: 6,
            max_threads: 0,
            prioritized: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RouterSettings {
    pub enabled: bool,
    pub max_passes: i32,
    pub stagnation_pass_limit: i32,
    pub start_necked: bool,
    pub priority_via_costs: Option<i32>,
    pub smd_net_via_cost_factor: Option<f64>,
    pub via_in_pad: Option<bool>,
    pub plane_as_priority: bool,
    pub plane_share_gap_um: Option<f64>,
    pub via_touching_pad: Option<bool>,
    pub via_centre_of_gravity: Option<bool>,
    pub fanout_via_pad_gap: Option<f64>,
    pub fanout_enabled: bool,
    pub fanout_max_passes: i32,
    pub fanout_min_escape_length_mm: Option<f64>,
    pub fanout_max_escape_length_mm: Option<f64>,
    pub fanout_max_milliseconds_per_pin: i64,
    pub fanout_ripup_allowed: bool,
    pub fanout_pin_sorting_order: String,
    pub fanout_max_items: i32,
    pub fanout_fallback_to_board_vias: bool,
    pub fanout_retry_without_escape_window: bool,
    pub fanout_strategy: String,
    pub fanout_two_layer_bga: String,
    pub fanout_bga_escape_enabled: bool,
    pub fanout_timeout_seconds: Option<u64>,
    pub exit_stubs: bool,
    pub ball_escape_order: String,
    pub optimizer_enabled: bool,
    pub optimizer: OptimizerSettings,
    pub via_costs: i32,
    pub plane_via_costs: i32,
    pub start_ripup_costs: i32,
    pub default_preferred_direction_trace_cost: f64,
    pub default_undesired_direction_trace_cost: f64,
    pub default_bend_cost: f64,
    pub preferred_direction_trace_cost: Vec<f64>,
    pub undesired_direction_trace_cost: Vec<f64>,
    pub layers: Vec<LayerSettings>,
    pub board_specific_trace_costs_applied: bool,
    pub copper_to_edge_clearance_um: Option<f64>,
    pub hole_clearance_um: Option<f64>,
    pub hole_to_hole_um: Option<f64>,
    pub clearance_tolerance_um: Option<f64>,
    pub plane_nets: Vec<String>,
    pub plane_as_obstacle: Option<bool>,
    pub neck_width_um: f64,
    pub exact_copper: Option<bool>,
    pub strict_drc: bool,
    pub trace_pull_tight_accuracy: i32,
    pub vias_allowed: bool,
    pub automatic_neckdown: bool,
    pub job_timeout_seconds: u64,
    pub deterministic: bool,
    pub autoroute_max_threads: usize,
    pub fallback_strategies: String,
    pub residual_repair_max_open: i32,
    pub min_passes: i32,
    pub shuffle_seed: u64,
    pub item_order_seed: Option<i64>,
    pub time_limit_mode: Option<TimeLimitMode>,
    pub multi_start: usize,
    pub max_bend_angle: f64,
    pub no_neckdown_classes: Vec<String>,
}

impl Default for RouterSettings {
    fn default() -> RouterSettings {
        RouterSettings {
            enabled: true,
            max_passes: 0,
            stagnation_pass_limit: 10,
            start_necked: true,
            priority_via_costs: None,
            smd_net_via_cost_factor: Some(0.1),
            via_in_pad: None,
            plane_as_priority: false,
            plane_share_gap_um: None,
            via_touching_pad: None,
            via_centre_of_gravity: None,
            fanout_via_pad_gap: Some(0.0),
            fanout_enabled: true,
            fanout_max_passes: 20,
            fanout_min_escape_length_mm: Some(2.5),
            fanout_max_escape_length_mm: Some(4.5),
            fanout_max_milliseconds_per_pin: 10_000,
            fanout_ripup_allowed: true,
            fanout_pin_sorting_order: "outer_first".to_string(),
            fanout_max_items: i32::MAX,
            fanout_fallback_to_board_vias: true,
            fanout_retry_without_escape_window: false,
            fanout_strategy: "eager".to_string(),
            fanout_two_layer_bga: "no_fanout".to_string(),
            fanout_bga_escape_enabled: true,
            fanout_timeout_seconds: None,
            exit_stubs: true,
            ball_escape_order: "auto".to_string(),
            optimizer_enabled: true,
            optimizer: OptimizerSettings::default(),
            via_costs: 50,
            plane_via_costs: 5,
            start_ripup_costs: 100,
            default_preferred_direction_trace_cost: 1.0,
            default_undesired_direction_trace_cost: 1.0,
            default_bend_cost: 0.0,
            preferred_direction_trace_cost: Vec::new(),
            undesired_direction_trace_cost: Vec::new(),
            layers: Vec::new(),
            board_specific_trace_costs_applied: false,
            copper_to_edge_clearance_um: Some(DEFAULT_COPPER_TO_EDGE_CLEARANCE_UM),
            hole_clearance_um: Some(0.0),
            hole_to_hole_um: Some(250.0),
            clearance_tolerance_um: Some(1.0),
            plane_nets: Vec::new(),
            plane_as_obstacle: Some(false),
            neck_width_um: 0.0,
            exact_copper: Some(true),
            strict_drc: false,
            trace_pull_tight_accuracy: 500,
            vias_allowed: true,
            automatic_neckdown: true,
            job_timeout_seconds: 30 * 60,
            deterministic: false,
            autoroute_max_threads: 0,
            fallback_strategies:
                "direct-first,fanout-retry,short-escape,open-escape,no-fanout,continue-auto-neck"
                    .to_string(),
            residual_repair_max_open: 4,
            min_passes: 0,
            shuffle_seed: 0,
            item_order_seed: None,
            time_limit_mode: None,
            multi_start: 4,
            max_bend_angle: 0.0,
            no_neckdown_classes: Vec::new(),
        }
    }
}

impl RouterSettings {
    pub fn for_board(board: &BasicBoard) -> RouterSettings {
        let mut settings = RouterSettings::default();
        settings.set_layer_count(board.layer_count().max(0) as usize);
        settings.apply_board_specific_optimizations(board);

        settings
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    pub fn set_layer_count(&mut self, layer_count: usize) {
        if self.layers.len() == layer_count {
            return;
        }

        self.board_specific_trace_costs_applied = false;
        self.layers = vec![
            LayerSettings {
                routable: Some(true),
                ..LayerSettings::default()
            };
            layer_count
        ];
        self.preferred_direction_trace_cost = vec![1.0; layer_count];
        self.undesired_direction_trace_cost = vec![1.0; layer_count];
    }

    pub fn apply_board_specific_optimizations(&mut self, board: &BasicBoard) {
        let horizontal_width = f64::from(board.bounding_box.width());
        let vertical_width = f64::from(board.bounding_box.height());
        let layer_count = board.layer_count().max(0) as usize;
        let horizontal_add_costs = 0.1 * (10.0 * horizontal_width / vertical_width).round();
        let vertical_add_costs = 0.1 * (10.0 * vertical_width / horizontal_width).round();

        if self.layers.len() != layer_count {
            self.board_specific_trace_costs_applied = false;
            self.layers.resize_with(layer_count, LayerSettings::default);
        }

        for costs in [
            &mut self.preferred_direction_trace_cost,
            &mut self.undesired_direction_trace_cost,
        ] {
            if costs.len() != layer_count {
                *costs = vec![0.0; layer_count];
                self.board_specific_trace_costs_applied = false;
            }
        }

        let mut current_preferred_horizontal = horizontal_width < vertical_width;
        let initialize_trace_costs = !self.board_specific_trace_costs_applied;

        for i in 0..layer_count {
            let is_signal = board.layer_structure.layers[i].is_signal;

            if is_signal {
                current_preferred_horizontal = !current_preferred_horizontal;
            }

            let is_inner_layer = i > 0 && i < layer_count - 1;
            let layer = &mut self.layers[i];

            if !is_signal && is_inner_layer {
                layer.routable = Some(false);
            } else if layer.routable.is_none() {
                layer.routable = Some(true);
            }

            layer.bend_cost.get_or_insert(self.default_bend_cost);
            let preferred_horizontal = *layer
                .preferred_direction_horizontal
                .get_or_insert(current_preferred_horizontal);

            if let Some(cost) = layer.preferred_direction_trace_cost {
                self.preferred_direction_trace_cost[i] = cost;
            } else if initialize_trace_costs {
                self.preferred_direction_trace_cost[i] =
                    self.default_preferred_direction_trace_cost;
            }

            if let Some(cost) = layer.undesired_direction_trace_cost {
                self.undesired_direction_trace_cost[i] = cost;
            } else if initialize_trace_costs {
                self.undesired_direction_trace_cost[i] = self
                    .default_undesired_direction_trace_cost
                    + if preferred_horizontal {
                        horizontal_add_costs
                    } else {
                        vertical_add_costs
                    };
            }
        }

        if !initialize_trace_costs {
            return;
        }

        let signal_layer_count = board.layer_structure.signal_layer_count();

        if signal_layer_count > 2 {
            let outer_add_costs = 0.2 * signal_layer_count as f64;

            for i in [0, layer_count - 1] {
                if self.layers[i].preferred_direction_trace_cost.is_none() {
                    self.preferred_direction_trace_cost[i] += outer_add_costs;
                }

                if self.layers[i].undesired_direction_trace_cost.is_none() {
                    self.undesired_direction_trace_cost[i] += outer_add_costs;
                }
            }
        }

        self.board_specific_trace_costs_applied = true;
    }

    pub fn apply_net_class_exclusions(&self, board: &mut BasicBoard) {
        let classes = &mut board.rules.net_classes;

        for i in 0..classes.count() {
            let id = classes.id_at(i);
            classes.get_mut(id).is_routed_first = false;
        }
    }

    pub fn priority_via_costs(&self) -> i32 {
        self.priority_via_costs
            .map_or(self.via_costs, |costs| costs.max(1))
    }

    pub fn set_via_costs(&mut self, value: i32) {
        self.via_costs = value.max(1);
    }

    pub fn set_plane_via_costs(&mut self, value: i32) {
        self.plane_via_costs = value.max(1);
    }

    pub fn set_start_ripup_costs(&mut self, value: i32) {
        self.start_ripup_costs = value.max(1);
    }

    pub fn time_limits(&self) -> TimeLimitMode {
        self.time_limit_mode.unwrap_or(if self.deterministic {
            TimeLimitMode::Count(10)
        } else {
            TimeLimitMode::Wall
        })
    }

    pub fn layer_active(&self, layer: usize) -> bool {
        self.layers
            .get(layer)
            .is_some_and(|l| l.routable.unwrap_or(true))
    }

    pub fn set_layer_active(&mut self, layer: usize, value: bool) {
        if let Some(l) = self.layers.get_mut(layer) {
            l.routable = Some(value);
        }
    }

    pub fn bend_cost(&self, layer: usize) -> f64 {
        match self.layers.get(layer) {
            None => 0.0,
            Some(LayerSettings {
                bend_cost: Some(cost),
                ..
            }) => *cost,
            Some(_) => self.default_bend_cost.clamp(MIN_BEND_COST, MAX_BEND_COST),
        }
    }

    pub fn preferred_direction_is_horizontal(&self, layer: usize) -> bool {
        self.layers
            .get(layer)
            .is_some_and(|l| l.preferred_direction_horizontal.unwrap_or(layer % 2 == 1))
    }

    pub fn set_preferred_direction_is_horizontal(&mut self, layer: usize, value: bool) {
        if let Some(l) = self.layers.get_mut(layer) {
            l.preferred_direction_horizontal = Some(value);
        }
    }

    pub fn preferred_direction_trace_costs(&self, layer: usize) -> f64 {
        let Some(l) = self.layers.get(layer) else {
            return 0.0;
        };

        l.preferred_direction_trace_cost
            .or_else(|| self.preferred_direction_trace_cost.get(layer).copied())
            .unwrap_or(1.0)
    }

    pub fn against_preferred_direction_trace_costs(&self, layer: usize) -> f64 {
        let Some(l) = self.layers.get(layer) else {
            return 0.0;
        };

        l.undesired_direction_trace_cost
            .or_else(|| self.undesired_direction_trace_cost.get(layer).copied())
            .unwrap_or(1.0)
    }

    pub fn set_preferred_direction_trace_costs(&mut self, layer: usize, value: f64) {
        self.set_trace_costs(layer, value, true);
    }

    pub fn set_against_preferred_direction_trace_costs(&mut self, layer: usize, value: f64) {
        self.set_trace_costs(layer, value, false);
    }

    fn set_trace_costs(&mut self, layer: usize, value: f64, preferred: bool) {
        let layer_count = self.layer_count();

        if layer >= layer_count {
            return;
        }

        let value = value.max(0.1);
        let (costs, slot) = if preferred {
            (
                &mut self.preferred_direction_trace_cost,
                &mut self.layers[layer].preferred_direction_trace_cost,
            )
        } else {
            (
                &mut self.undesired_direction_trace_cost,
                &mut self.layers[layer].undesired_direction_trace_cost,
            )
        };

        if costs.len() != layer_count {
            *costs = vec![0.0; layer_count];
        }

        costs[layer] = value;
        *slot = Some(value);
        self.board_specific_trace_costs_applied = true;
    }

    pub fn trace_costs(&self) -> Vec<ExpansionCostFactor> {
        (0..self.preferred_direction_trace_cost.len())
            .map(|i| {
                let preferred = self.preferred_direction_trace_costs(i);
                let against = self.against_preferred_direction_trace_costs(i);

                if self.preferred_direction_is_horizontal(i) {
                    ExpansionCostFactor::new(preferred, against)
                } else {
                    ExpansionCostFactor::new(against, preferred)
                }
            })
            .collect()
    }

    pub fn fanout_min_escape_length_um(&self) -> f64 {
        self.fanout_min_escape_length_mm
            .map_or(500.0, |mm| mm * 1000.0)
    }

    pub fn fanout_max_escape_length_um(&self) -> f64 {
        self.fanout_max_escape_length_mm
            .map_or(3000.0, |mm| mm * 1000.0)
    }

    pub fn uses_direct_pin_routing(&self) -> bool {
        self.fanout_strategy.eq_ignore_ascii_case("direct_first")
    }

    pub fn neckdown_allowed(&self, board: &BasicBoard, net: i32) -> bool {
        let Some(net) = board.rules.nets.get(net) else {
            return true;
        };
        let class = board.rules.net_classes.get(net.net_class());

        !self
            .no_neckdown_classes
            .iter()
            .any(|c| c.eq_ignore_ascii_case(class.name()))
    }

    pub fn neck_width_um(&self) -> f64 {
        self.neck_width_um.max(0.0)
    }
}
