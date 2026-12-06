// ported from: autoroute/pipeline/AutorouteConnectionRouter.java, autoroute/pipeline/BatchAutorouter.java, board/model/items/Item.java, board/model/items/ConductionArea.java, board/facade/BasicBoard.java

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use oxitrace_board::datastructures::{TimeBudget, TimeLimit, WorkLimit};
use oxitrace_board::facade::{BasicBoard, OptChangedAreaRequest};
use oxitrace_board::items::{Item, ItemKind, ItemSet};
use oxitrace_geometry::FloatLine;

use super::autoroute_airline_calculator::calculate_airline;
use super::batch_autorouter::JobBudget;
use crate::autoroute_attempt_result::{AutorouteAttemptResult, AutorouteAttemptState};
use crate::maze::{
    AutorouteControl, AutorouteDatabase, AutorouteEngine, ConnectionRequest, ExpansionCostFactor,
    connectable_items,
};
use crate::settings::RouterSettings;

pub struct ConnectionAttempt<'a> {
    pub item: &'a Arc<Item>,
    pub net_number: i32,
    pub ripped_items: &'a mut ItemSet,
    pub ripup_costs: Option<&'a mut HashMap<i32, i32>>,
    pub pass_no: i32,
    pub nets_not_to_rip: &'a [i32],
}

pub struct ConnectionRouter {
    pub settings: RouterSettings,
    pub trace_costs: Vec<ExpansionCostFactor>,
    pub start_ripup_costs: i32,
    pub trace_pull_tight_accuracy: i32,
    pub remove_unconnected_vias: bool,
    pub retain_autoroute_database: bool,
    pub start_necked: bool,
    pub necked_route_nets: BTreeSet<i32>,
    pub air_line: Option<FloatLine>,
    pub database: AutorouteDatabase,
    pub job: Option<Arc<JobBudget>>,
    aimed_at_plane_only: bool,
}

pub(crate) fn unconnected_set(board: &BasicBoard, item: &Arc<Item>, net_number: i32) -> ItemSet {
    if !item.contains_net(net_number) {
        return ItemSet::new();
    }

    let connected = item.connected_set(board, net_number);

    connectable_items(board, net_number)
        .into_iter()
        .filter(|i| !connected.contains_key(&i.key()))
        .map(|i| (i.key(), i))
        .collect()
}

fn covers_all_planes_of_net(
    board: &BasicBoard,
    connected: &ItemSet,
    unconnected: &ItemSet,
    net_number: i32,
) -> bool {
    let on_plane = connected
        .values()
        .any(|item| item.is_conduction_area() && !item.is_fractured(board));
    let has_pin = connected.values().any(|item| item.is_pin());

    if !on_plane {
        return false;
    }

    if !has_pin {
        return true;
    }

    unconnected
        .values()
        .filter(|item| item.is_conduction_area())
        .all(|area| area.is_floating_fragment(board, net_number))
        && !connected.values().any(|item| {
            item.is_conduction_area() && item.has_unreached_pin_island(board, connected)
        })
}

fn power_layer_planes(board: &BasicBoard, items: &ItemSet) -> ItemSet {
    items
        .iter()
        .filter(|(_, item)| match &item.kind {
            ItemKind::ConductionArea(area) => {
                item.component_id <= 0
                    && !board.layer_structure.layers[area.area.layer as usize].is_signal
                    && !item.is_fractured(board)
            }
            _ => false,
        })
        .map(|(key, item)| (*key, Arc::clone(item)))
        .collect()
}

fn without_fractured_areas(board: &BasicBoard, items: ItemSet) -> ItemSet {
    let filtered: ItemSet = items
        .iter()
        .filter(|(_, item)| !item.is_fractured(board))
        .map(|(key, item)| (*key, Arc::clone(item)))
        .collect();

    if filtered.is_empty() { items } else { filtered }
}

#[derive(Clone, Copy)]
struct Endpoints<'a> {
    start: &'a ItemSet,
    dest: &'a ItemSet,
    time_limit: &'a dyn TimeBudget,
}

struct JobBoundBudget<'a> {
    connection: &'a dyn TimeBudget,
    job: Option<&'a JobBudget>,
}

impl TimeBudget for JobBoundBudget<'_> {
    fn limit_exceeded(&self) -> bool {
        self.connection.limit_exceeded() || self.job.is_some_and(JobBudget::interrupts_search)
    }

    fn multiply(&self, factor: f64) {
        self.connection.multiply(factor);
    }
}

fn connection_time_limit(pass_no: i32, deterministic: bool) -> Box<dyn TimeBudget> {
    time_budget(
        (100_000.0 * 2f64.powi(pass_no - 1)).min(f64::from(i32::MAX)) as i32,
        deterministic,
    )
}

pub(crate) fn time_budget(max_milliseconds: i32, deterministic: bool) -> Box<dyn TimeBudget> {
    if deterministic {
        Box::new(WorkLimit::new(max_milliseconds.saturating_mul(10)))
    } else {
        Box::new(TimeLimit::new(max_milliseconds))
    }
}

impl ConnectionRouter {
    pub(crate) fn for_worker(&self) -> ConnectionRouter {
        ConnectionRouter {
            settings: self.settings.clone(),
            trace_costs: self.trace_costs.clone(),
            start_ripup_costs: self.start_ripup_costs,
            trace_pull_tight_accuracy: self.trace_pull_tight_accuracy,
            remove_unconnected_vias: self.remove_unconnected_vias,
            retain_autoroute_database: false,
            start_necked: self.start_necked,
            necked_route_nets: self.necked_route_nets.clone(),
            air_line: None,
            database: AutorouteDatabase::default(),
            job: self.job.clone(),
            aimed_at_plane_only: false,
        }
    }

    pub fn new(board: &BasicBoard, settings: RouterSettings) -> ConnectionRouter {
        let start_necked = settings.start_necked;
        let mut necked_route_nets = BTreeSet::new();

        if start_necked {
            for trace_item in board.traces() {
                let Some(trace) = trace_item.trace() else {
                    continue;
                };

                if let [net] = trace_item.net_numbers[..]
                    && board.rules.nets.get(net).is_some()
                    && trace.half_width < board.rules.trace_half_width(net, trace.layer)
                {
                    necked_route_nets.insert(net);
                }
            }
        }

        ConnectionRouter {
            trace_costs: settings.trace_costs(),
            start_ripup_costs: settings.start_ripup_costs,
            trace_pull_tight_accuracy: settings.trace_pull_tight_accuracy,
            remove_unconnected_vias: !settings.fanout_enabled,
            retain_autoroute_database: false,
            start_necked,
            necked_route_nets,
            air_line: None,
            database: AutorouteDatabase::default(),
            job: None,
            aimed_at_plane_only: false,
            settings,
        }
    }

    pub fn route(
        &mut self,
        board: &mut BasicBoard,
        attempt: &mut ConnectionAttempt,
    ) -> AutorouteAttemptResult {
        let result = self.route_once(board, attempt, true);

        if self.aimed_at_plane_only
            && matches!(
                result.state,
                AutorouteAttemptState::Failed | AutorouteAttemptState::InsertError
            )
        {
            return self.route_once(board, attempt, false);
        }

        result
    }

    fn nets_not_to_rip_for(
        &self,
        board: &BasicBoard,
        routed_first: bool,
        remembered: &[i32],
    ) -> Vec<i32> {
        let mut result: BTreeSet<i32> = remembered.iter().copied().collect();

        if !routed_first {
            result.extend((1..=board.rules.nets.max_net_number()).filter(|&i| {
                board
                    .rules
                    .nets
                    .get(i)
                    .is_some_and(|net| net.is_routed_first(&board.rules))
            }));
        }

        result.into_iter().collect()
    }

    fn new_control(
        &self,
        board: &BasicBoard,
        attempt: &ConnectionAttempt,
        via_costs: i32,
        nets_not_to_rip: Vec<i32>,
    ) -> AutorouteControl {
        let mut ctrl = AutorouteControl::with_costs(
            board,
            attempt.net_number,
            self.settings.clone(),
            via_costs,
            self.trace_costs.clone(),
        );
        ctrl.ripup_allowed = true;
        ctrl.ripup_costs = self.start_ripup_costs * attempt.pass_no;
        ctrl.nets_not_to_rip = nets_not_to_rip;
        ctrl.remove_unconnected_vias = self.remove_unconnected_vias;

        ctrl
    }

    fn pull_tight(&self, board: &mut BasicBoard, ctrl: &AutorouteControl) {
        board.opt_changed_area(OptChangedAreaRequest {
            only_net_no_arr: &[],
            clip_shape: None,
            accuracy: self.trace_pull_tight_accuracy,
            trace_costs: Some(&ctrl.trace_costs),
            stoppable: None,
            time_limit: 0,
            keep_point: None,
            keep_point_layer: 0,
        });
    }

    fn autoroute(
        &mut self,
        board: &mut BasicBoard,
        attempt: &mut ConnectionAttempt,
        ctrl: &AutorouteControl,
        endpoints: Endpoints,
    ) -> AutorouteAttemptResult {
        let engine = self.database.init_autoroute(
            board,
            attempt.net_number,
            ctrl.trace_clearance_class_index,
            self.retain_autoroute_database,
        );

        AutorouteEngine::autoroute_connection(
            &engine,
            board,
            ConnectionRequest {
                start_set: endpoints.start,
                dest_set: endpoints.dest,
                ctrl,
                budget: endpoints.time_limit,
            },
            attempt.ripped_items,
            attempt.ripup_costs.as_deref_mut(),
        )
    }

    fn route_once(
        &mut self,
        board: &mut BasicBoard,
        attempt: &mut ConnectionAttempt,
        plane_only: bool,
    ) -> AutorouteAttemptResult {
        self.aimed_at_plane_only = false;
        let net_number = attempt.net_number;
        let route_net = board.rules.nets.get(net_number);
        let contains_plane = route_net.is_some_and(|net| net.contains_plane());
        let routed_first = route_net.is_some_and(|net| net.is_routed_first(&board.rules));
        let signal_via_costs = if routed_first {
            self.settings.priority_via_costs()
        } else {
            self.settings.via_costs
        };
        let via_costs = if contains_plane {
            self.settings.plane_via_costs.min(signal_via_costs)
        } else {
            signal_via_costs
        };
        let nets_not_to_rip =
            self.nets_not_to_rip_for(board, routed_first, attempt.nets_not_to_rip);
        let ctrl = self.new_control(board, attempt, via_costs, nets_not_to_rip);
        let unconnected = unconnected_set(board, attempt.item, net_number);

        if unconnected.is_empty() {
            return AutorouteAttemptResult::new(AutorouteAttemptState::NoUnconnectedNets);
        }

        let connected = attempt.item.connected_set(board, net_number);
        let (start_set, dest_set) = if contains_plane {
            if covers_all_planes_of_net(board, &connected, &unconnected, net_number) {
                return AutorouteAttemptResult::new(AutorouteAttemptState::ConnectedToPlane);
            }

            let planes = power_layer_planes(board, &unconnected);

            if plane_only && !planes.is_empty() {
                self.aimed_at_plane_only = true;
                (connected, planes)
            } else {
                (connected, unconnected)
            }
        } else {
            (unconnected, connected)
        };
        let start_set = without_fractured_areas(board, start_set);
        let dest_set = without_fractured_areas(board, dest_set);

        self.air_line = calculate_airline(board, &start_set, &dest_set);
        let time_limit = connection_time_limit(attempt.pass_no, self.settings.deterministic);
        let job = self.job.clone();
        let time_limit = JobBoundBudget {
            connection: time_limit.as_ref(),
            job: job.as_deref(),
        };
        let endpoints = Endpoints {
            start: &start_set,
            dest: &dest_set,
            time_limit: &time_limit,
        };
        let neck_width_um = self.settings.neck_width_um();

        if self.start_necked
            && neck_width_um > 0.0
            && self.necked_route_nets.contains(&net_number)
            && let Some(started) =
                self.retry_connection_necked(board, attempt, &ctrl, via_costs, endpoints, true)
        {
            return started;
        }

        let result = self.autoroute(board, attempt, &ctrl, endpoints);

        if result.state == AutorouteAttemptState::Routed {
            self.pull_tight(board, &ctrl);
        }

        if matches!(
            result.state,
            AutorouteAttemptState::Failed | AutorouteAttemptState::InsertError
        ) && neck_width_um > 0.0
            && let Some(necked) =
                self.retry_connection_necked(board, attempt, &ctrl, via_costs, endpoints, false)
        {
            return necked;
        }

        result
    }

    fn retry_connection_necked(
        &mut self,
        board: &mut BasicBoard,
        attempt: &mut ConnectionAttempt,
        original: &AutorouteControl,
        via_costs: i32,
        endpoints: Endpoints,
        planned: bool,
    ) -> Option<AutorouteAttemptResult> {
        if !self.settings.neckdown_allowed(board, attempt.net_number) {
            return None;
        }

        let neck_half_width = AutorouteControl::neck_half_width(board, &self.settings);
        let narrower_somewhere = (0..original.layer_count)
            .any(|i| original.layer_active[i] && original.trace_half_width[i] > neck_half_width);

        if !narrower_somewhere {
            return None;
        }

        let mut neck_ctrl =
            self.new_control(board, attempt, via_costs, original.nets_not_to_rip.clone());

        for i in 0..neck_ctrl.layer_count {
            let compensation =
                neck_ctrl.compensated_trace_half_width[i] - neck_ctrl.trace_half_width[i];
            neck_ctrl.trace_half_width[i] = neck_ctrl.trace_half_width[i].min(neck_half_width);
            neck_ctrl.compensated_trace_half_width[i] =
                neck_ctrl.trace_half_width[i] + compensation;
            neck_ctrl.update_trace_clearance_offset(i as i32, board);
        }

        let result = self.autoroute(board, attempt, &neck_ctrl, endpoints);

        if result.state != AutorouteAttemptState::Routed {
            return planned.then_some(result);
        }

        self.necked_route_nets.insert(attempt.net_number);
        self.pull_tight(board, &neck_ctrl);

        Some(result)
    }
}
