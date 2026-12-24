// ported from: autoroute/pipeline/BatchAutorouter.java, autoroute/BoardHistory.java, core/scoring/BoardStatistics.java, board/model/items/Item.java

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use oxitrace_board::datastructures::{TimeBudget, TimeLimit, WorkLimit};
use oxitrace_board::drc::{ClearanceViolation, all_clearance_violations, board_unit_to_um};
use oxitrace_board::facade::{BasicBoard, OptChangedAreaRequest};
use oxitrace_board::items::{Item, ItemKind, ItemSet, StopConnectionOption};

use super::autoroute_connection_router::ConnectionRouter;
use super::ball_grid::BallEscapeOrder;
use super::ripup_memory::RipupMemory;
use crate::connectable::is_connectable;
use crate::maze::ExpansionCostFactor;
use crate::net_incompletes::{incomplete_count, items_by_net, maximum_connections};
use crate::settings::RouterSettings;

pub const MAXIMUM_TRIES_ON_THE_SAME_BOARD: i32 = 3;
pub const STOP_AT_PASS_MINIMUM: usize = 8;
pub const STOP_AT_PASS_MODULO: i32 = 4;
pub const STAGNATION_SCORE_THRESHOLD: f32 = 0.5;
pub const LAST_MILE_INCOMPLETE_LIMIT: i32 = 8;
pub const LAST_MILE_STAGNATION_PASSES: i32 = 3;
pub const LAST_MILE_MAX_ATTEMPTS: i32 = 2;
pub const MAX_HISTORY_SIZE: usize = 30;
pub const FANOUT_RECOVERY_STAGNATION_PASSES: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Completed,
    MaxPasses,
    Stagnation,
    NoImprovement,
    TimedOut,
    Cancelled,
    Repeated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutePhase {
    Autoroute,
    Optimize,
    Done,
}

pub trait JobControl: Send + Sync {
    fn cancel_requested(&self) -> bool;

    fn checkpoint(&self, board: &BasicBoard, phase: RoutePhase, pass: i32);

    fn progress(&self, _board: &BasicBoard) {}

    fn candidate(&self, _board: &BasicBoard) {}

    fn settled(&self, _open: &BTreeSet<i32>) -> bool {
        false
    }

    fn concurrent_attempts(&self) -> usize {
        1
    }

    fn races_alone(&self) -> bool {
        false
    }

    fn rival_running(&self) -> bool {
        false
    }
}

pub struct JobBudget {
    budget: Box<dyn TimeBudget>,
    deadline: Option<Instant>,
    deterministic: bool,
    timed_out: AtomicBool,
    cancelled: AtomicBool,
    control: Option<Arc<dyn JobControl>>,
}

impl JobBudget {
    pub fn new(settings: &RouterSettings, control: Option<Arc<dyn JobControl>>) -> JobBudget {
        let seconds = i32::try_from(settings.job_timeout_seconds).unwrap_or(i32::MAX);
        let budget: Box<dyn TimeBudget> = if settings.deterministic {
            Box::new(WorkLimit::new(seconds.saturating_mul(100)))
        } else {
            Box::new(TimeLimit::new(seconds.saturating_mul(1000)))
        };

        JobBudget {
            budget,
            deadline: Instant::now().checked_add(Duration::from_secs(settings.job_timeout_seconds)),
            deterministic: settings.deterministic,
            timed_out: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            control,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        if !self.cancelled.load(Ordering::Relaxed)
            && self.control.as_ref().is_some_and(|c| c.cancel_requested())
        {
            self.cancelled.store(true, Ordering::Relaxed);
        }

        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn checkpoint(&self, board: &BasicBoard, phase: RoutePhase, pass: i32) {
        if let Some(control) = &self.control {
            control.checkpoint(board, phase, pass);
        }
    }

    pub fn progress(&self, board: &BasicBoard) {
        if let Some(control) = &self.control {
            control.progress(board);
        }
    }

    pub fn candidate(&self, board: &BasicBoard) {
        if let Some(control) = &self.control
            && !self.deterministic
        {
            control.candidate(board);
        }
    }

    pub fn settled(&self, open: &BTreeSet<i32>) -> bool {
        self.control.as_ref().is_some_and(|c| c.settled(open))
    }

    pub fn races_alone(&self) -> bool {
        self.control.as_ref().is_some_and(|c| c.races_alone())
    }

    pub fn rival_running(&self) -> bool {
        self.control.as_ref().is_some_and(|c| c.rival_running())
    }

    pub fn time_left(&self) -> Duration {
        self.deadline.map_or(Duration::MAX, |d| {
            d.saturating_duration_since(Instant::now())
        })
    }

    pub fn concurrent_attempts(&self) -> usize {
        self.control.as_ref().map_or(1, |c| c.concurrent_attempts())
    }

    pub fn is_timed_out(&self) -> bool {
        if !self.timed_out.load(Ordering::Relaxed)
            && (self.is_cancelled() || self.budget.limit_exceeded())
        {
            self.timed_out.store(true, Ordering::Relaxed);
        }

        self.timed_out.load(Ordering::Relaxed)
    }

    pub fn interrupts_search(&self) -> bool {
        if self.deterministic {
            self.is_cancelled()
        } else {
            self.is_timed_out()
        }
    }
}

pub struct DrcPenalty {
    pub difficulty: f64,
    pub fixable_count: i32,
    pub fixable_shortfall_um: f64,
}

pub fn router_score(maximum: i32, incomplete: i32, drc: &DrcPenalty) -> f32 {
    let connections = f64::from(maximum.max(0));
    let incomplete = f64::from(incomplete.max(0));
    let split = 0.5;
    let first_half_weight = f64::from(1000.0f32 / 3.0);
    let second_half_weight = f64::from(2000.0f32 / 3.0);
    let (first_half_open, second_half_open) = if connections <= 0.0 {
        (0.0, 0.0)
    } else {
        let open_fraction = incomplete / connections;

        (
            ((open_fraction - split) / (1.0 - split)).clamp(0.0, 1.0),
            (open_fraction / split).min(1.0),
        )
    };
    let unrouted_penalty =
        first_half_weight * first_half_open + second_half_weight * second_half_open;
    let drc_penalty = 25.0 * f64::from(drc.fixable_count) / drc.difficulty
        + 300.0 * drc.fixable_shortfall_um / 1000.0 / drc.difficulty;

    (1000.0 - unrouted_penalty - drc_penalty).max(0.0) as f32
}

fn difficulty(board: &BasicBoard) -> f64 {
    let pins = board.items().filter(|i| i.is_pin()).count() as i32;
    let signal_layers = match board.layer_structure.signal_layer_count() as i32 {
        0 => board.layer_count(),
        n => n,
    };
    let complexity = (pins * signal_layers).max(1);

    f64::from(complexity as f32).max(1.0)
}

pub struct BoardScore {
    pub score: f32,
    pub incomplete: i32,
    pub violations: Vec<ClearanceViolation>,
}

pub fn scored_board(board: &BasicBoard) -> BoardScore {
    let incomplete = incomplete_count(board);
    let violations = all_clearance_violations(board);
    let to_um = board_unit_to_um(board);
    let fixable: Vec<&ClearanceViolation> =
        violations.iter().filter(|v| !v.is_unfixable()).collect();
    let fixable_shortfall_um = if fixable.is_empty() {
        0.0
    } else {
        fixable
            .iter()
            .map(|v| (v.expected_clearance - v.actual_clearance).max(0.0) * to_um)
            .sum::<f64>()
            .max(0.0)
    };
    let drc = DrcPenalty {
        difficulty: difficulty(board),
        fixable_count: fixable.len() as i32,
        fixable_shortfall_um,
    };

    BoardScore {
        score: router_score(maximum_connections(board), incomplete, &drc),
        incomplete,
        violations,
    }
}

pub fn board_score(board: &BasicBoard) -> (f32, i32) {
    let scored = scored_board(board);

    (scored.score, scored.incomplete)
}

pub fn board_hash(board: &BasicBoard) -> u64 {
    let mut hasher = DefaultHasher::new();

    for item in board.items() {
        item.id.hash(&mut hasher);
        item.net_numbers.hash(&mut hasher);
        format!("{:?}", item.fixed_state).hash(&mut hasher);

        match &item.kind {
            ItemKind::PolylineTrace(trace) => {
                trace.layer.hash(&mut hasher);
                trace.half_width.hash(&mut hasher);
                format!("{:?}", trace.polyline.lines).hash(&mut hasher);
            }
            ItemKind::Via(via) => {
                via.padstack_id.hash(&mut hasher);
                (via.center.x, via.center.y).hash(&mut hasher);
            }
            _ => {}
        }
    }

    hasher.finish()
}

struct HistoryEntry {
    board: BasicBoard,
    hash: u64,
    score: f32,
    restore_count: i32,
}

#[derive(Default)]
pub struct BoardHistory {
    boards: Vec<HistoryEntry>,
}

impl BoardHistory {
    pub fn add(&mut self, board: &BasicBoard) {
        let hash = board_hash(board);

        if self.boards.iter().any(|e| e.hash == hash) {
            return;
        }

        let (score, _) = board_score(board);

        if self.boards.len() >= MAX_HISTORY_SIZE {
            let mut worst_index = 0;

            for (i, entry) in self.boards.iter().enumerate().skip(1) {
                if entry.score < self.boards[worst_index].score {
                    worst_index = i;
                }
            }

            if score <= self.boards[worst_index].score {
                return;
            }

            self.boards.remove(worst_index);
        }

        self.boards.push(HistoryEntry {
            board: board.snapshot_without_search_trees(),
            hash,
            score,
            restore_count: 0,
        });
    }

    pub fn max_score(&self) -> f32 {
        self.boards.iter().map(|e| e.score).fold(0.0, f32::max)
    }

    pub fn size(&self) -> usize {
        self.boards.len()
    }

    pub fn restore_board(&mut self, max_allowed_restore_count: i32) -> Option<(BasicBoard, usize)> {
        let max_allowed = if max_allowed_restore_count <= 0 {
            i32::MAX
        } else {
            max_allowed_restore_count
        };

        self.boards.sort_by(|a, b| b.score.total_cmp(&a.score));
        let index = self
            .boards
            .iter()
            .position(|e| e.restore_count <= max_allowed)?;
        let entry = &mut self.boards[index];
        entry.restore_count += 1;
        let hash = entry.hash;
        let rank = self
            .boards
            .iter()
            .position(|e| e.hash == hash)
            .unwrap_or(index)
            + 1;

        Some((self.boards[index].board.deep_copy(), rank))
    }
}

#[derive(Clone, Debug)]
pub struct PassState {
    pub previous_incomplete_nets: BTreeSet<i32>,
    pub previous_incomplete_count: i32,
    pub stagnation_count: i32,
}

impl Default for PassState {
    fn default() -> PassState {
        PassState {
            previous_incomplete_nets: BTreeSet::new(),
            previous_incomplete_count: -1,
            stagnation_count: 0,
        }
    }
}

pub struct BatchAutorouter {
    pub settings: RouterSettings,
    pub connection_router: ConnectionRouter,
    pub ripup_memory: RipupMemory,
    pub last_stop_reason: Option<StopReason>,
    pub strategy_name: Option<String>,
    pub passes: i32,
    pub(crate) failure_counts: HashMap<i32, i32>,
    pub(crate) pass_state: PassState,
    pub(crate) job: Arc<JobBudget>,
    pub nets_left_unrouted: BTreeSet<i32>,
    pub pass_loop_start_hash: Option<u64>,
    pub repeated_pass_loop_starts: Option<HashSet<u64>>,
    pub fanout_timed_out: bool,
    ball_escape_order: Option<Option<Arc<BallEscapeOrder>>>,
    stop_autorouter: bool,
}

impl BatchAutorouter {
    pub fn new(
        board: &BasicBoard,
        settings: RouterSettings,
        remove_unconnected_vias: bool,
        job: Arc<JobBudget>,
    ) -> BatchAutorouter {
        let mut connection_router = ConnectionRouter::new(board, settings.clone());
        connection_router.remove_unconnected_vias = remove_unconnected_vias;
        connection_router.job = Some(Arc::clone(&job));

        BatchAutorouter {
            settings,
            connection_router,
            ripup_memory: RipupMemory::default(),
            last_stop_reason: None,
            strategy_name: None,
            passes: 0,
            failure_counts: HashMap::new(),
            pass_state: PassState::default(),
            job,
            nets_left_unrouted: BTreeSet::new(),
            pass_loop_start_hash: None,
            repeated_pass_loop_starts: None,
            fanout_timed_out: false,
            ball_escape_order: None,
            stop_autorouter: false,
        }
    }

    pub fn for_optimizing_item(
        board: &BasicBoard,
        settings: RouterSettings,
        with_preferred_directions: bool,
        start_ripup_costs: i32,
        job: Arc<JobBudget>,
    ) -> BatchAutorouter {
        let mut router = BatchAutorouter::new(board, settings, true, job);
        let connection_router = &mut router.connection_router;
        connection_router.start_ripup_costs = start_ripup_costs;
        connection_router.start_necked = false;

        if !with_preferred_directions {
            connection_router.trace_costs = (0..board.layer_count().max(0) as usize)
                .map(|i| {
                    let cost = router.settings.preferred_direction_trace_costs(i);

                    ExpansionCostFactor::new(cost, cost)
                })
                .collect();
        }

        router
    }

    pub(crate) fn ball_escape_order(&mut self, board: &BasicBoard) -> Option<Arc<BallEscapeOrder>> {
        self.ball_escape_order
            .get_or_insert_with(|| {
                BallEscapeOrder::of(board, &self.settings.ball_escape_order).map(Arc::new)
            })
            .clone()
    }

    pub fn is_stop_requested(&mut self) -> bool {
        if !self.stop_autorouter && self.job.is_timed_out() {
            self.stop_autorouter = true;
        }

        self.stop_autorouter
    }

    pub(crate) fn stop_for(&mut self, reason: StopReason) {
        self.last_stop_reason.get_or_insert(reason);
        self.stop_autorouter = true;
    }

    pub(crate) fn is_router_enabled(&self) -> bool {
        self.settings.enabled && self.settings.max_passes >= 0
    }

    pub(crate) fn nets_not_to_rip_for(&self, net: i32) -> Vec<i32> {
        self.ripup_memory.nets_not_to_rip(net).into_iter().collect()
    }

    pub fn remove_tails(&self, board: &mut BasicBoard, option: StopConnectionOption) {
        board.start_marking_changed_area();
        board.remove_trace_tails(-1, option);
        board.opt_changed_area(OptChangedAreaRequest {
            only_net_no_arr: &[],
            clip_shape: None,
            accuracy: self.connection_router.trace_pull_tight_accuracy,
            trace_costs: Some(&self.connection_router.trace_costs),
            stoppable: None,
            time_limit: 0,
            keep_point: None,
            keep_point_layer: 0,
        });
    }

    pub fn autoroute_items(&self, board: &BasicBoard) -> Vec<Arc<Item>> {
        let net_item_counts: HashMap<i32, usize> = items_by_net(board)
            .into_iter()
            .map(|(net, items)| (net, items.len()))
            .collect();
        let mut handled: HashSet<i32> = HashSet::new();
        let mut planes_by_net: HashMap<i32, NetPlanes> = HashMap::new();
        let mut plane_items = Vec::new();
        let mut signal_items = Vec::new();

        for item in board.items() {
            if !is_connectable(item) || item.is_routable() || handled.contains(&item.id) {
                continue;
            }

            let mut needs_routing = false;
            let mut has_plane_net = false;

            for &net in &item.net_numbers {
                if self.nets_left_unrouted.contains(&net) {
                    continue;
                }

                let connected = item.connected_set(board, net);

                for connected_item in connected.values() {
                    if connected_item.net_count() <= 1 {
                        handled.insert(connected_item.id);
                    }
                }

                let net_item_count = net_item_counts.get(&net).copied().unwrap_or(0);

                if connected.len() < net_item_count && !has_ignored_nets(board, item) {
                    if board
                        .rules
                        .nets
                        .get(net)
                        .is_some_and(|n| n.contains_plane())
                    {
                        let planes = planes_by_net
                            .entry(net)
                            .or_insert_with(|| NetPlanes::new(board, net));

                        if planes.covers_all(&connected) {
                            continue;
                        }

                        has_plane_net = true;
                    }

                    needs_routing = true;
                }
            }

            if needs_routing {
                if has_plane_net {
                    plane_items.push(Arc::clone(item));
                } else {
                    signal_items.push(Arc::clone(item));
                }
            }
        }

        plane_items.extend(signal_items);

        plane_items
    }
}

struct NetPlanes {
    all: Vec<i32>,
    with_pins: Vec<i32>,
    fractured_island_pins: Vec<Arc<Item>>,
}

impl NetPlanes {
    fn new(board: &BasicBoard, net: i32) -> NetPlanes {
        let mut all = Vec::new();
        let mut with_pins = Vec::new();
        let mut fractured_island_pins = Vec::new();

        for area in board
            .items()
            .filter(|i| i.is_conduction_area() && i.contains_net(net))
        {
            if area.is_fractured(board) {
                area.collect_pins_on_fractured_islands(board, &mut fractured_island_pins);
                continue;
            }

            all.push(area.id);

            if area.reaches_pin_of_net(board, net) {
                with_pins.push(area.id);
            }
        }

        NetPlanes {
            all,
            with_pins,
            fractured_island_pins,
        }
    }

    fn covers_all(&self, connected: &ItemSet) -> bool {
        let contains = |id: &i32| connected.contains_key(&std::cmp::Reverse(*id));

        if !self.all.iter().any(contains) {
            return false;
        }

        let reached = self.with_pins.iter().filter(|id| contains(id)).count();

        if reached == 0 {
            return true;
        }

        reached >= self.with_pins.len()
            && self
                .fractured_island_pins
                .iter()
                .all(|pin| connected.contains_key(&pin.key()))
    }
}

pub fn has_ignored_nets(board: &BasicBoard, item: &Item) -> bool {
    item.net_numbers.iter().any(|&n| {
        board.rules.nets.get(n).is_some_and(|net| {
            net.is_ignored_by_autorouter()
                || board
                    .rules
                    .net_classes
                    .get(net.net_class())
                    .is_ignored_by_autorouter
        })
    })
}

pub fn is_plane_item(board: &BasicBoard, item: &Item) -> bool {
    item.net_numbers.iter().any(|&n| {
        board
            .rules
            .nets
            .get(n)
            .is_some_and(|net| net.contains_plane())
    })
}
