// ported from: autoroute/maze/AutorouteControl.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::ItemKind;
pub use oxitrace_board::optimize::ExpansionCostFactor;
use oxitrace_board::optimize::trace_shover::ShoveDepths;
use oxitrace_board::structure::Unit;
use oxitrace_geometry::Point;

use super::autoroute_engine::TRACE_WIDTH_TOLERANCE;
use crate::congestion::Congestion;
use crate::connectable::is_connectable;
use crate::settings::RouterSettings;

#[derive(Clone, Debug)]
pub struct ViaCost {
    pub to_layer: Vec<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViaMask {
    pub from_layer: i32,
    pub to_layer: i32,
    pub attach_smd_allowed: bool,
}

#[derive(Clone, Debug)]
pub struct AutorouteControl {
    pub settings: RouterSettings,
    pub congestion: Option<Arc<Congestion>>,
    pub trace_costs: Vec<ExpansionCostFactor>,
    pub bend_costs: Vec<f64>,
    pub with_neckdown: bool,
    pub layer_active: Vec<bool>,
    pub layer_count: usize,
    pub trace_half_width: Vec<i32>,
    pub compensated_trace_half_width: Vec<i32>,
    pub trace_clearance_offset: Vec<i32>,
    pub via_radii: Vec<f64>,
    pub add_via_costs: Vec<ViaCost>,
    pub trace_clearance_class_index: i32,
    pub vias_allowed: bool,
    pub attach_smd_allowed: bool,
    pub via_in_pad: bool,
    pub via_touching_pad: bool,
    pub centre_of_gravity_via_candidate: bool,
    pub fanout_via_pad_gap: f64,
    pub min_normal_via_cost: f64,
    pub ripup_allowed: bool,
    pub ripup_costs: i32,
    pub ripup_pass_no: i32,
    pub nets_not_to_rip: Vec<i32>,
    pub is_fanout: bool,
    pub fanout_start_pin_name: Option<String>,
    pub fanout_start_pin_center: Option<Point>,
    pub fanout_start_pin_layer: i32,
    pub ignore_escape_window: bool,
    pub remove_unconnected_vias: bool,
    pub via_rule: usize,
    pub net_number: i32,
    pub via_clearance_class: i32,
    pub via_infos: Vec<ViaMask>,
    pub via_lower_bound: i32,
    pub via_upper_bound: i32,
    pub max_via_radius: f64,
    pub tidy_region_width: i32,
    pub pull_tight_accuracy: i32,
    pub max_shove_trace_recursion_depth: i32,
    pub max_shove_via_recursion_depth: i32,
    pub max_spring_over_recursion_depth: i32,
    pub min_cheap_via_cost: f64,
}

fn net_items(
    board: &BasicBoard,
    net_number: i32,
) -> impl Iterator<Item = &oxitrace_board::items::Item> {
    board
        .items()
        .map(|item| item.as_ref())
        .filter(move |item| is_connectable(item) && item.contains_net(net_number))
}

fn is_smd_pin(board: &BasicBoard, item: &oxitrace_board::items::Item) -> bool {
    matches!(item.kind, ItemKind::Pin(_)) && item.first_layer(board) == item.last_layer(board)
}

fn is_pure_smd_net(board: &BasicBoard, net_number: i32) -> bool {
    let mut items = net_items(board, net_number).peekable();

    if items.peek().is_none() {
        return false;
    }

    items.all(|item| is_smd_pin(board, item))
}

fn has_smd_pin(board: &BasicBoard, net_number: i32) -> bool {
    net_items(board, net_number).any(|item| is_smd_pin(board, item))
}

impl AutorouteControl {
    pub fn new(board: &BasicBoard, net_number: i32, settings: RouterSettings) -> AutorouteControl {
        let trace_costs = settings.trace_costs();
        let via_costs = settings.via_costs;

        AutorouteControl::with_costs(board, net_number, settings, via_costs, trace_costs)
    }

    pub fn with_costs(
        board: &BasicBoard,
        net_number: i32,
        settings: RouterSettings,
        via_costs: i32,
        trace_costs: Vec<ExpansionCostFactor>,
    ) -> AutorouteControl {
        let layer_count = board.layer_count().max(0) as usize;
        let via_in_pad = settings.via_in_pad == Some(true);
        let via_touching_pad = settings.via_touching_pad == Some(true);
        let fanout_via_pad_gap = settings.fanout_via_pad_gap.map_or(0.0, |gap| gap.max(0.0));
        let centre_of_gravity_via_candidate = settings.via_centre_of_gravity.unwrap_or(!via_in_pad);
        let bend_costs = (0..layer_count).map(|i| settings.bend_cost(i)).collect();
        let layer_active = (0..layer_count)
            .map(|i| board.layer_structure.layers[i].is_signal && settings.layer_active(i))
            .collect();
        let mut control = AutorouteControl {
            congestion: None,
            vias_allowed: settings.vias_allowed,
            with_neckdown: settings.automatic_neckdown
                && settings.neckdown_allowed(board, net_number),
            settings,
            trace_costs,
            bend_costs,
            layer_active,
            layer_count,
            trace_half_width: vec![0; layer_count],
            compensated_trace_half_width: vec![0; layer_count],
            trace_clearance_offset: vec![0; layer_count],
            via_radii: vec![0.0; layer_count],
            add_via_costs: vec![
                ViaCost {
                    to_layer: vec![0; layer_count]
                };
                layer_count
            ],
            trace_clearance_class_index: 0,
            attach_smd_allowed: false,
            via_in_pad,
            via_touching_pad,
            centre_of_gravity_via_candidate,
            fanout_via_pad_gap,
            min_normal_via_cost: 0.0,
            ripup_allowed: false,
            ripup_costs: 1000,
            ripup_pass_no: 1,
            nets_not_to_rip: Vec::new(),
            is_fanout: false,
            fanout_start_pin_name: None,
            fanout_start_pin_center: None,
            fanout_start_pin_layer: -1,
            ignore_escape_window: false,
            remove_unconnected_vias: true,
            via_rule: 0,
            net_number: 0,
            via_clearance_class: 0,
            via_infos: Vec::new(),
            via_lower_bound: 0,
            via_upper_bound: layer_count as i32,
            max_via_radius: 0.0,
            tidy_region_width: i32::MAX,
            pull_tight_accuracy: 500,
            max_shove_trace_recursion_depth: 20,
            max_shove_via_recursion_depth: 8,
            max_spring_over_recursion_depth: 8,
            min_cheap_via_cost: 0.0,
        };
        control.init_net(net_number, board, via_costs);

        control
    }

    pub fn shove_depths(&self) -> ShoveDepths {
        ShoveDepths::new(
            self.max_shove_trace_recursion_depth,
            self.max_shove_via_recursion_depth,
        )
        .with_spring_over(self.max_spring_over_recursion_depth)
    }

    pub fn via_attach_allowed(&self, via_attach_smd_allowed: bool) -> bool {
        via_attach_smd_allowed
            || ((self.via_in_pad || self.via_touching_pad) && self.attach_smd_allowed)
    }

    fn trace_clearance_offset_for(&self, board: &BasicBoard, layer: i32) -> i32 {
        let matrix = &board.rules.clearance_matrix;
        let class = self.trace_clearance_class_index;
        let safety_margin =
            matrix.value(class, class, layer, true) - matrix.value(class, class, layer, false);

        self.compensated_trace_half_width[layer as usize] + TRACE_WIDTH_TOLERANCE + safety_margin
    }

    fn init_net(&mut self, net_number: i32, board: &BasicBoard, via_costs: i32) {
        self.net_number = net_number;
        let rules = &board.rules;
        let net_class = rules
            .nets
            .get(net_number)
            .map(|net| rules.net_classes.get(net.net_class()));

        match net_class {
            Some(net_class) => {
                self.trace_clearance_class_index = net_class.trace_clearance_class();
                self.via_rule = net_class.via_rule().unwrap_or(0);
            }
            None => {
                self.trace_clearance_class_index = 1;
                self.via_rule = 0;
            }
        }

        for i in 0..self.layer_count {
            let layer = i as i32;
            let width_net = if net_number > 0 { net_number } else { 1 };
            self.trace_half_width[i] = rules.trace_half_width(width_net, layer);
            self.compensated_trace_half_width[i] = self.trace_half_width[i]
                + rules
                    .clearance_matrix
                    .clearance_compensation_value(self.trace_clearance_class_index, layer);
            self.trace_clearance_offset[i] = self.trace_clearance_offset_for(board, layer);

            if net_class.is_some_and(|c| !c.is_active_routing_layer(layer)) {
                self.layer_active[i] = false;
            }
        }

        self.rebuild_via_info(board, via_costs, net_number);
    }

    pub fn trace_clearance_offset(&self, layer: i32) -> i32 {
        if layer < 0 || layer as usize >= self.layer_count {
            return 0;
        }

        self.trace_clearance_offset[layer as usize]
    }

    pub fn update_trace_clearance_offset(&mut self, layer: i32, board: &BasicBoard) {
        if layer >= 0 && (layer as usize) < self.layer_count {
            self.trace_clearance_offset[layer as usize] =
                self.trace_clearance_offset_for(board, layer);
        }
    }

    pub fn rebuild_via_info(&mut self, board: &BasicBoard, via_costs: i32, net_number: i32) {
        let rules = &board.rules;
        let via_rule = rules.via_rules.get(self.via_rule);
        let padstacks = board.library.padstacks.as_ref();

        self.via_clearance_class = if via_rule.via_count() > 0 {
            rules.via_infos.get(via_rule.via(0)).clearance_class_index()
        } else {
            1
        };
        self.via_infos = Vec::with_capacity(via_rule.via_count());
        self.attach_smd_allowed = false;

        for i in 0..via_rule.via_count() {
            let current_via = rules.via_infos.get(via_rule.via(i));

            if current_via.attach_smd_allowed() {
                self.attach_smd_allowed = true;
            }

            let Some(padstack) = padstacks.and_then(|p| p.get(current_via.padstack())) else {
                continue;
            };
            let from_layer = padstack.from_layer();
            let to_layer = padstack.to_layer();

            for j in from_layer..=to_layer {
                let current_radius = padstack.shape(j).map_or(0.0, |s| 0.5 * s.max_width());
                let radius = &mut self.via_radii[j as usize];
                *radius = radius.max(current_radius);
            }

            self.via_infos.push(ViaMask {
                from_layer,
                to_layer,
                attach_smd_allowed: current_via.attach_smd_allowed(),
            });
        }

        let pure_smd_net = is_pure_smd_net(board, net_number);
        let has_smd = has_smd_pin(board, net_number);

        if !self.attach_smd_allowed && self.layer_count > 1 && has_smd {
            self.attach_smd_allowed = true;

            for mask in &mut self.via_infos {
                mask.attach_smd_allowed = true;
            }
        }

        for j in 0..self.layer_count {
            self.via_radii[j] = self.via_radii[j].max(f64::from(self.trace_half_width[j]));
            self.max_via_radius = self.max_via_radius.max(self.via_radii[j]);
        }

        let mut via_cost_factor = self.max_via_radius.max(1.0);

        if pure_smd_net {
            via_cost_factor *= self.settings.smd_net_via_cost_factor.unwrap_or(0.1);
        }

        self.min_normal_via_cost = f64::from(via_costs) * via_cost_factor;
        self.min_cheap_via_cost = 0.8 * self.min_normal_via_cost;
        self.apply_signal_layer_via_surcharge(board, net_number, via_cost_factor);
    }

    fn apply_signal_layer_via_surcharge(
        &mut self,
        board: &BasicBoard,
        net_number: i32,
        via_cost_factor: f64,
    ) {
        for cost in &mut self.add_via_costs {
            cost.to_layer.fill(0);
        }

        if net_number <= 0 {
            return;
        }

        let mut plane_layer = vec![false; self.layer_count];
        let mut any_plane = false;

        for item in board.items() {
            let ItemKind::ConductionArea(area) = &item.kind else {
                continue;
            };
            let layer = area.area.layer;

            if layer >= 0
                && (layer as usize) < self.layer_count
                && !board.layer_structure.layers[layer as usize].is_signal
                && item.contains_net(net_number)
            {
                plane_layer[layer as usize] = true;
                any_plane = true;
            }
        }

        if !any_plane {
            return;
        }

        let routed_first = board
            .rules
            .nets
            .get(net_number)
            .is_some_and(|net| net.is_routed_first(&board.rules));
        let signal_cost = if routed_first {
            self.settings.priority_via_costs()
        } else {
            self.settings.via_costs
        };
        let plane_cost = self.settings.plane_via_costs;
        let base_cost = signal_cost.min(plane_cost);
        self.min_normal_via_cost = f64::from(base_cost) * via_cost_factor;
        self.min_cheap_via_cost = 0.8 * self.min_normal_via_cost;
        let signal_surcharge =
            (f64::from(signal_cost - base_cost) * via_cost_factor).round() as i32;
        let plane_surcharge = (f64::from(plane_cost - base_cost) * via_cost_factor).round() as i32;

        for i in 0..self.layer_count {
            for j in 0..self.layer_count {
                if i != j {
                    let touches_plane = plane_layer[i] || plane_layer[j];
                    self.add_via_costs[i].to_layer[j] = if touches_plane {
                        plane_surcharge
                    } else {
                        signal_surcharge
                    };
                }
            }
        }
    }

    pub fn neck_half_width(board: &BasicBoard, settings: &RouterSettings) -> i32 {
        let neck_width_um = settings.neck_width_um();
        let min_half_width = board.rules.min_allowed_trace_half_width();

        if neck_width_um <= 0.0 {
            return min_half_width;
        }

        let board_resolution = board.communication.resolution.max(1);
        let neck_width = Unit::scale(
            neck_width_um * f64::from(board_resolution),
            Unit::Um,
            board.communication.unit,
        )
        .round() as i32;

        (neck_width / 2).max(1).max(min_half_width)
    }
}
