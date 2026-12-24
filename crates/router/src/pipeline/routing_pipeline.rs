// ported from: autoroute/pipeline/RoutingPipeline.java, autoroute/pipeline/RoutingFallback.java, autoroute/pipeline/RoutingFallbackRunner.java, autoroute/pipeline/RoutingSupervisor.java

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use oxitrace_board::drc::{ClearanceBaseline, ClearanceViolation, all_clearance_violations};
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};

use super::ball_grid::apply_two_layer_bga;
use super::batch_autorouter::{
    BatchAutorouter, JobBudget, JobControl, RoutePhase, StopReason, scored_board,
};
use super::batch_fanout::smd_pins;
use super::batch_optimizer::{BatchOptimizer, OptimizerSummary};
use super::dangling_copper::remove_dangling_copper;
use super::design_blocks::blocked_airline_count;
use super::exit_stubs;
use super::memory_pressure::memory_low;
use crate::board_statistics::{BoardStatistics, bounds};
use crate::net_incompletes::{all_airlines, incomplete_count};
use crate::settings::{OptimizerSettings, RouterSettings, TimeLimitMode};

const AUTO_NECK_WIDTH_UM: f64 = 150.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strategy {
    pub name: &'static str,
    pub needs_fanout: bool,
    pub continue_best: bool,
    pub fanout_only: bool,
}

const KNOWN: [Strategy; 10] = [
    strategy("no-neck", false, false, false),
    strategy("continue-auto-neck", false, false, false),
    strategy("continue-fine-neck", false, true, false),
    strategy("fanout-retry", true, false, true),
    strategy("short-escape", true, false, true),
    strategy("open-escape", true, false, false),
    strategy("direct-first", true, false, false),
    strategy("no-fanout", true, false, false),
    strategy("continue", false, false, false),
    strategy("continue-no-neck", false, false, false),
];

const fn strategy(
    name: &'static str,
    needs_fanout: bool,
    continue_best: bool,
    fanout_only: bool,
) -> Strategy {
    Strategy {
        name,
        needs_fanout,
        continue_best,
        fanout_only,
    }
}

impl Strategy {
    pub fn find(name: &str) -> Option<Strategy> {
        KNOWN
            .into_iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    fn apply(self, settings: &mut RouterSettings) {
        match self.name {
            "no-neck" | "continue-no-neck" => settings.neck_width_um = 0.0,
            "continue-auto-neck" => settings.neck_width_um = AUTO_NECK_WIDTH_UM,
            "continue-fine-neck" => settings.neck_width_um = settings.neck_width_um.min(100.0),
            "fanout-retry" => settings.fanout_retry_without_escape_window = true,
            "short-escape" => settings.fanout_min_escape_length_mm = Some(0.0),
            "open-escape" => {
                settings.fanout_min_escape_length_mm = Some(0.0);
                settings.fanout_max_escape_length_mm = Some(1000.0);
                settings.smd_net_via_cost_factor = Some(1.0);
            }
            "direct-first" => settings.fanout_strategy = "direct_first".to_string(),
            "no-fanout" => settings.fanout_enabled = false,
            _ => {}
        }
    }
}

pub fn parse_strategies(spec: &str) -> Vec<Strategy> {
    let mut result = Vec::new();

    for name in spec.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if name.eq_ignore_ascii_case("none") {
            return Vec::new();
        }

        if let Some(known) = Strategy::find(name)
            && !result.contains(&known)
        {
            result.push(known);
        }
    }

    result
}

fn applicable(
    strategies: &[Strategy],
    settings: &RouterSettings,
    fanout_runs: bool,
) -> Vec<Strategy> {
    let neck = settings.neck_width_um;
    let necking = neck > 0.0;

    strategies
        .iter()
        .copied()
        .filter(|s| {
            !(s.needs_fanout && !fanout_runs)
                && match s.name {
                    "no-neck" | "continue-no-neck" => necking,
                    "continue-fine-neck" => neck > 100.0,
                    "continue-auto-neck" => !necking && settings.automatic_neckdown,
                    _ => true,
                }
        })
        .collect()
}

fn is_retryable(reason: Option<StopReason>) -> bool {
    matches!(
        reason,
        Some(StopReason::Stagnation | StopReason::NoImprovement | StopReason::Completed)
    )
}

fn routable_open(board: &BasicBoard) -> i32 {
    let (outcome, _) = Outcome::of("race", board);

    outcome.unrouted - outcome.design_blocked
}

fn residual(settings: &RouterSettings, open: i32) -> bool {
    open > 0 && open <= settings.residual_repair_max_open
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub strategy: &'static str,
    pub unrouted: i32,
    pub new_or_changed: i32,
    pub violations: i32,
    pub design_blocked: i32,
    pub score: f32,
}

impl Outcome {
    fn of(strategy: &'static str, board: &BasicBoard) -> (Outcome, Option<Arc<ClearanceBaseline>>) {
        let scored = scored_board(board);
        let unrouted = scored.incomplete;
        let violations = scored.violations.len() as i32;
        let new_or_changed = new_or_changed_count(
            board,
            &scored.violations,
            board.clearance_baseline.as_deref(),
        );
        let baseline =
            (violations > 0).then(|| Arc::new(ClearanceBaseline::new(board, &scored.violations)));
        let design_blocked = if unrouted > 0 {
            blocked_airline_count(board, &all_airlines(board))
        } else {
            0
        };

        (
            Outcome {
                strategy,
                unrouted,
                new_or_changed,
                violations,
                design_blocked,
                score: scored.score,
            },
            baseline,
        )
    }

    fn is_complete_and_clean(&self) -> bool {
        self.unrouted - self.design_blocked == 0 && self.new_or_changed == 0
    }

    fn rank(&self, other: &Outcome) -> Ordering {
        self.new_or_changed
            .cmp(&other.new_or_changed)
            .then_with(|| self.compare(other))
    }

    fn compare(&self, other: &Outcome) -> Ordering {
        self.unrouted
            .cmp(&other.unrouted)
            .then_with(|| self.new_or_changed.cmp(&other.new_or_changed))
            .then_with(|| self.violations.cmp(&other.violations))
            .then_with(|| other.score.total_cmp(&self.score))
    }
}

struct Attempt {
    id: usize,
    outcome: Outcome,
    baseline: Option<Arc<ClearanceBaseline>>,
    board: BasicBoard,
    router: BatchAutorouter,
}

fn new_or_changed_count(
    board: &BasicBoard,
    violations: &[ClearanceViolation],
    baseline: Option<&ClearanceBaseline>,
) -> i32 {
    if violations.is_empty() {
        return 0;
    }

    baseline.map_or(violations.len() as i32, |b| {
        b.count_new_or_changed(board, violations)
    })
}

fn replaces(candidate: &Attempt, incumbent: &Attempt) -> bool {
    let changed = if candidate.outcome.violations == 0 {
        0
    } else {
        match &incumbent.baseline {
            None => candidate.outcome.violations,
            Some(baseline) => baseline.count_new_or_changed(
                &candidate.board,
                &all_clearance_violations(&candidate.board),
            ),
        }
    };

    changed == 0
        && candidate.outcome.new_or_changed <= incumbent.outcome.new_or_changed
        && candidate.outcome.compare(&incumbent.outcome) == Ordering::Less
}

fn stop_alternatives(best: &Outcome, reason: Option<StopReason>) -> bool {
    best.is_complete_and_clean() || reason == Some(StopReason::TimedOut)
}

fn prepared_attempt(
    mut board: BasicBoard,
    settings: RouterSettings,
    keep_fanout_vias: bool,
    name: &'static str,
    job: Arc<JobBudget>,
    pass_loop_starts: &HashSet<u64>,
) -> Attempt {
    let remove_unconnected_vias = !keep_fanout_vias && !settings.fanout_enabled;
    let mut router = BatchAutorouter::new(&board, settings, remove_unconnected_vias, job);
    router.strategy_name = Some(name.to_string());

    if Strategy::find(name).is_some_and(|s| s.fanout_only) {
        router.repeated_pass_loop_starts = Some(pass_loop_starts.clone());
    }

    router.run_batch_loop(&mut board);

    let (outcome, baseline) = Outcome::of(name, &board);

    Attempt {
        id: 0,
        outcome,
        baseline,
        board,
        router,
    }
}

struct FallbackRunner<'a> {
    settings: &'a RouterSettings,
    job: Arc<JobBudget>,
    next_id: usize,
    pass_loop_starts: HashSet<u64>,
    default_time: Duration,
}

impl FallbackRunner<'_> {
    fn run_prepared(
        &mut self,
        board: BasicBoard,
        settings: RouterSettings,
        keep_fanout_vias: bool,
        name: &'static str,
    ) -> Attempt {
        let mut attempt = prepared_attempt(
            board,
            settings,
            keep_fanout_vias,
            name,
            Arc::clone(&self.job),
            &self.pass_loop_starts,
        );
        self.next_id += 1;
        attempt.id = self.next_id;

        attempt
    }

    fn run_alternatives_in_parallel(
        &mut self,
        alternatives: &[Strategy],
        input: &BasicBoard,
        in_order: bool,
    ) -> Vec<Attempt> {
        let stops: Vec<Arc<AtomicBool>> = alternatives.iter().map(|_| Arc::default()).collect();
        let starts = &self.pass_loop_starts;
        let mut attempts = thread::scope(|scope| {
            let handles = alternatives
                .iter()
                .enumerate()
                .map(|(i, strategy)| {
                    let mut settings = self.settings.clone();
                    strategy.apply(&mut settings);
                    let control = RaceControl {
                        parent: Arc::clone(&self.job),
                        stop: Arc::clone(&stops[i]),
                        forward: false,
                        tail: None,
                        rank: 0,
                    };
                    let job = Arc::new(JobBudget::new(&settings, Some(Arc::new(control))));
                    let board = input.deep_copy();
                    let superseded = &stops[if in_order { i } else { 0 }..];

                    scope.spawn(move || {
                        let attempt =
                            prepared_attempt(board, settings, false, strategy.name, job, starts);

                        if attempt.outcome.is_complete_and_clean() {
                            for stop in superseded {
                                stop.store(true, AtomicOrdering::Relaxed);
                            }
                        }

                        attempt
                    })
                })
                .collect::<Vec<_>>();

            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .collect::<Vec<_>>()
        });

        for attempt in &mut attempts {
            self.next_id += 1;
            attempt.id = self.next_id;
        }

        attempts
    }

    fn run_continuations(&mut self, mut best: Attempt, continuations: &[Strategy]) -> Attempt {
        for strategy in continuations {
            if best.outcome.is_complete_and_clean() || self.job.is_timed_out() {
                break;
            }

            if !strategy.continue_best && !residual(self.settings, best.outcome.unrouted) {
                break;
            }

            let mut settings = self.settings.clone();
            strategy.apply(&mut settings);
            settings.fanout_enabled = false;
            let attempt = self.run_prepared(best.board.deep_copy(), settings, true, strategy.name);

            if replaces(&attempt, &best) {
                best = attempt;
            } else if !strategy.continue_best {
                break;
            }
        }

        best
    }

    fn run(
        &mut self,
        board: &mut BasicBoard,
        default: BatchAutorouter,
        strategies: &[Strategy],
        input: Option<&BasicBoard>,
    ) -> BatchAutorouter {
        let (best, best_baseline) = Outcome::of("default", board);

        if best.is_complete_and_clean() || !is_retryable(default.last_stop_reason) {
            return default;
        }

        let fanout_runs = self.settings.fanout_enabled && !smd_pins(board).is_empty();
        let (continuations, alternatives): (Vec<Strategy>, Vec<Strategy>) =
            applicable(strategies, self.settings, fanout_runs)
                .into_iter()
                .partition(|s| s.continue_best);
        let residual_repair = residual(self.settings, best.unrouted);

        if alternatives.is_empty() && continuations.is_empty() && !residual_repair {
            return default;
        }

        if let Some(hash) = default.pass_loop_start_hash {
            self.pass_loop_starts.insert(hash);
        }

        let mut best_attempt = Attempt {
            id: 0,
            outcome: best,
            baseline: best_baseline,
            board: board.clone(),
            router: default,
        };
        let mut continued_from = None;

        if residual_repair && !alternatives.is_empty() {
            best_attempt = self.run_continuations(best_attempt, &self.automatic_continuations());
            continued_from = Some(best_attempt.id);
        }

        let one_by_one = self.settings.deterministic || self.job.races_alone();

        if let Some(input) = input
            && !one_by_one
            && alternatives.len() > 1
            && !self.job.is_timed_out()
            && !best_attempt.outcome.is_complete_and_clean()
        {
            for attempt in self.run_alternatives_in_parallel(&alternatives, input, false) {
                if attempt.router.last_stop_reason != Some(StopReason::Repeated)
                    && replaces(&attempt, &best_attempt)
                {
                    best_attempt = attempt;
                }
            }
        }

        let sequential = if self.settings.deterministic
            || one_by_one && self.job.time_left() > self.default_time
        {
            alternatives.as_slice()
        } else {
            &[]
        };

        'attempts: for batch in sequential.chunks(self.job.concurrent_attempts()) {
            let Some(input) = input else {
                break;
            };

            if self.job.is_timed_out() || best_attempt.outcome.is_complete_and_clean() {
                break;
            }

            let attempts = if let [strategy] = batch {
                let mut settings = self.settings.clone();
                strategy.apply(&mut settings);

                vec![self.run_prepared(input.deep_copy(), settings, false, strategy.name)]
            } else {
                self.run_alternatives_in_parallel(batch, input, true)
            };

            for (strategy, attempt) in batch.iter().zip(attempts) {
                let start = attempt
                    .router
                    .pass_loop_start_hash
                    .filter(|_| strategy.fanout_only);
                let reason = if start.is_some_and(|hash| self.pass_loop_starts.contains(&hash)) {
                    Some(StopReason::Repeated)
                } else {
                    attempt.router.last_stop_reason
                };

                if reason != Some(StopReason::Repeated) {
                    if reason != Some(StopReason::TimedOut) {
                        self.pass_loop_starts.extend(start);
                    }

                    if replaces(&attempt, &best_attempt) {
                        best_attempt = attempt;
                    }
                }

                if stop_alternatives(&best_attempt.outcome, reason) {
                    break 'attempts;
                }
            }
        }

        let mut after = continuations;

        if continued_from != Some(best_attempt.id) {
            after.extend(self.automatic_continuations());
        }

        if !after.is_empty() {
            best_attempt = self.run_continuations(best_attempt, &after);
        }

        if self.job.races_alone() {
            best_attempt = self.use_spare_time(best_attempt);
        }

        *board = best_attempt.board;

        best_attempt.router
    }

    fn use_spare_time(&mut self, mut best: Attempt) -> Attempt {
        let job = Arc::new(JobBudget::new(
            self.settings,
            Some(Arc::new(SpareTime {
                parent: Arc::clone(&self.job),
            })),
        ));

        for seed in 1.. {
            if best.outcome.is_complete_and_clean() || job.is_cancelled() {
                break;
            }

            let mut settings = best.router.settings.clone();
            settings.fanout_enabled = false;
            settings.item_order_seed = Some(seed);
            let attempt = prepared_attempt(
                best.board.deep_copy(),
                settings,
                true,
                SPARE_TIME_STRATEGY,
                Arc::clone(&job),
                &self.pass_loop_starts,
            );
            let stuck = attempt.router.passes <= 1;

            if replaces(&attempt, &best) {
                best = attempt;
            } else if stuck {
                break;
            }
        }

        best
    }

    fn automatic_continuations(&self) -> Vec<Strategy> {
        let mut result: Vec<Strategy> = Strategy::find("continue").into_iter().collect();

        if self.settings.neck_width_um > 0.0 {
            result.extend(Strategy::find("continue-no-neck"));
        }

        result
    }
}

const MAX_RACE_ROUNDS: usize = 4;
const RESIDUAL_ROUNDS: u32 = 3;
const FIRST_RESIDUAL_LEVEL: u32 = 3;
const MEMORY_DROP_INTERVAL: Duration = Duration::from_millis(500);
const TAIL_OPEN_LIMIT: i32 = 3;
const SMALL_BOARD_CONNECTIONS: i32 = 16;
const LEAD_RACER: usize = 0;
const LEAD_HEAD_START: Duration = Duration::from_secs(1);
const MIN_TAIL_GRACE: Duration = Duration::from_secs(8);
const SLOW_RACE_TIME: Duration = Duration::from_secs(120);
const SLOW_FIRST_PASS_TIME: Duration = Duration::from_secs(30);
const TAIL_POLL: Duration = Duration::from_millis(100);
const MIN_OPTIMIZER_TIME: Duration = Duration::from_secs(5);
const REPAIR_ROUNDS: usize = 2;
const REPAIR_PASSES: i32 = 4;
const REPAIR_SECONDS: u64 = 30;
const SPARE_TIME_STRATEGY: &str = "reorder";
const REFERENCE_STRATEGY: &str = "reference";
const REFERENCE_LENGTH_TOLERANCE: f32 = 0.05;

#[derive(Clone, Debug)]
pub struct RoutingSummary {
    pub stop_reason: Option<StopReason>,
    pub strategy: Option<String>,
    pub passes: i32,
    pub optimizer: Option<OptimizerSummary>,
}

pub fn route_board(board: &mut BasicBoard, settings: &RouterSettings) -> RoutingSummary {
    route_board_with(board, settings, None)
}

struct ContenderControl {
    parent: Option<Arc<dyn JobControl>>,
    stop: Arc<AtomicBool>,
    deadline: Option<Instant>,
    forward: bool,
    optimizing: Arc<AtomicBool>,
    rival_routed: Option<Arc<AtomicBool>>,
}

impl JobControl for ContenderControl {
    fn cancel_requested(&self) -> bool {
        (self.stop.load(AtomicOrdering::Relaxed) && !self.optimizing.load(AtomicOrdering::Relaxed))
            || self.deadline.is_some_and(|d| Instant::now() >= d)
            || self.parent.as_ref().is_some_and(|p| p.cancel_requested())
    }

    fn checkpoint(&self, board: &BasicBoard, phase: RoutePhase, pass: i32) {
        if phase == RoutePhase::Optimize {
            self.optimizing.store(true, AtomicOrdering::Relaxed);
        }

        if let Some(parent) = self.parent.as_ref().filter(|_| self.forward)
            && phase != RoutePhase::Done
        {
            parent.checkpoint(board, phase, pass);
        }
    }

    fn progress(&self, board: &BasicBoard) {
        if let Some(parent) = self.parent.as_ref().filter(|_| self.forward) {
            parent.progress(board);
        }
    }

    fn candidate(&self, board: &BasicBoard) {
        if let Some(parent) = self.parent.as_ref().filter(|_| self.forward) {
            parent.candidate(board);
        }
    }

    fn concurrent_attempts(&self) -> usize {
        available_cores()
    }

    fn rival_running(&self) -> bool {
        self.rival_routed
            .as_ref()
            .is_some_and(|routed| !routed.load(AtomicOrdering::Relaxed))
    }
}

fn as_saved_in_session(board: &BasicBoard) -> BasicBoard {
    let mut saved = board.clone();

    for via in board.items().filter(|i| i.is_via()) {
        let mut item = Item::clone(via);

        if item.padstack(board).is_some_and(|p| !p.attach_allowed)
            && let ItemKind::Via(via) = &mut item.kind
            && via.attach_allowed
        {
            via.attach_allowed = false;
            saved.remove_item(item.id);
            saved.insert_item(item);
        }
    }

    saved
}

fn worse_than_reference(candidate: &BasicBoard, reference: &BasicBoard) -> bool {
    let [ours, theirs] = [candidate, reference]
        .map(|board| BoardStatistics::new(&as_saved_in_session(board), bounds(board)));

    ours.incomplete_count > theirs.incomplete_count
        || ours.violation_count > theirs.violation_count
        || ours.incomplete_count == theirs.incomplete_count
            && (ours.via_count > theirs.via_count
                || ours.trace_length_mm
                    > theirs.trace_length_mm * (1.0 + REFERENCE_LENGTH_TOLERANCE))
}

pub fn route_board_with(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    control: Option<Arc<dyn JobControl>>,
) -> RoutingSummary {
    let threads = available_cores();

    if settings.deterministic
        || !settings.enabled
        || settings.max_passes < 0
        || settings.autoroute_max_threads != 0
        || threads < 2
    {
        return route_contender(board, settings, control);
    }

    let mut reference = board.clone();
    let reference_settings = RouterSettings {
        deterministic: true,
        optimizer: OptimizerSettings {
            max_threads: match settings.optimizer.max_threads {
                0 => threads,
                n => n,
            },
            ..settings.optimizer.clone()
        },
        ..settings.clone()
    };
    let deadline = Instant::now().checked_add(Duration::from_secs(settings.job_timeout_seconds));
    let reference_complete = Arc::new(AtomicBool::new(false));
    let reference_routed = Arc::new(AtomicBool::new(false));
    let own_control = Some(Arc::new(ContenderControl {
        parent: control.clone(),
        stop: Arc::clone(&reference_complete),
        deadline: None,
        forward: true,
        optimizing: Arc::default(),
        rival_routed: Some(Arc::clone(&reference_routed)),
    }) as Arc<dyn JobControl>);
    let reference_control = Some(Arc::new(ContenderControl {
        parent: control.clone(),
        stop: Arc::default(),
        deadline,
        forward: false,
        optimizing: Arc::clone(&reference_routed),
        rival_routed: None,
    }) as Arc<dyn JobControl>);

    let (mut summary, mut reference_summary) = thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let summary = route_contender(&mut reference, &reference_settings, reference_control);

            if Outcome::of(REFERENCE_STRATEGY, &reference)
                .0
                .is_complete_and_clean()
            {
                reference_complete.store(true, AtomicOrdering::Relaxed);
            }

            reference_routed.store(true, AtomicOrdering::Relaxed);

            summary
        });
        let summary = route_contender(board, settings, own_control);

        (
            summary,
            handle
                .join()
                .unwrap_or_else(|e| std::panic::resume_unwind(e)),
        )
    });

    if !control.as_ref().is_some_and(|c| c.cancel_requested()) {
        if reference_summary.stop_reason == Some(StopReason::Cancelled) {
            reference_summary.stop_reason = Some(StopReason::TimedOut);
        }

        if summary.stop_reason == Some(StopReason::Cancelled) {
            summary.stop_reason = reference_summary.stop_reason;
        }
    }

    if reference_summary.stop_reason == Some(StopReason::TimedOut) {
        repair_new_violations(
            &mut reference,
            settings,
            &Arc::new(JobBudget::new(settings, control.clone())),
            reference_summary.passes,
        );
    }

    reference.split_traces_at_junctions();

    if worse_than_reference(board, &reference) {
        *board = reference;
        summary = reference_summary;
        summary.strategy = Some(REFERENCE_STRATEGY.to_string());
    }

    if let Some(control) = &control {
        control.checkpoint(board, RoutePhase::Done, summary.passes);
    }

    summary
}

fn route_contender(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    control: Option<Arc<dyn JobControl>>,
) -> RoutingSummary {
    let started = Instant::now();
    board.deterministic_limits = matches!(settings.time_limits(), TimeLimitMode::Count(_));

    if board.clearance_baseline.is_none() {
        let violations = all_clearance_violations(board);
        board.clearance_baseline = Some(Arc::new(ClearanceBaseline::new(board, &violations)));
    }

    let job = Arc::new(JobBudget::new(settings, control));
    let remove_unconnected_vias = !settings.fanout_enabled;
    let mut settings = settings.clone();
    apply_two_layer_bga(&mut settings, board);
    let settings = &settings;
    let router_enabled = settings.enabled && settings.max_passes >= 0;
    let mut router = BatchAutorouter::new(
        board,
        settings.clone(),
        remove_unconnected_vias,
        Arc::clone(&job),
    );
    let stop = Arc::new(AtomicBool::new(false));
    let (racers, tail) = if incomplete_count(board) <= SMALL_BOARD_CONNECTIONS {
        (Vec::new(), Arc::default())
    } else {
        build_racers(settings, board, Vec::new(), &job, &stop)
    };
    let exit_stub_items = exit_stubs::apply(settings, board);

    if router_enabled && !job.is_timed_out() && racers.len() > 1 {
        let mut round = (racers, tail);
        let mut rounds = 1;
        let mut residual_rounds = 0;
        let input = board.clone();
        let mut restarted_from: Option<BasicBoard> = None;

        loop {
            let entry = restarted_from
                .take()
                .or_else(|| (rounds > 1).then(|| board.clone()));
            let (winner, cut, mut alternates) = race(board, round.0, &stop, &round.1);

            let improved = match entry {
                Some(entry)
                    if !Outcome::of("race", board)
                        .0
                        .rank(&Outcome::of("race", &entry).0)
                        .is_lt() =>
                {
                    *board = entry;

                    false
                }
                _ => {
                    router = winner;

                    true
                }
            };
            let retry = !(improved && cut)
                && !round.1.is_slow()
                && residual_rounds < RESIDUAL_ROUNDS
                && residual(settings, routable_open(board));

            if !(retry || improved && cut && rounds < MAX_RACE_ROUNDS) || job.is_timed_out() {
                break;
            }

            if retry {
                residual_rounds += 1;
                restarted_from = Some(std::mem::replace(board, input.clone()));
                alternates.clear();
            }

            rounds += 1;
            round = build_racers(
                &perturbed(settings, residual_rounds),
                board,
                alternates,
                &job,
                &stop,
            );
        }
    } else if router_enabled && !job.is_timed_out() {
        router = autoroute(board, router, true);
    } else if settings.fanout_enabled && !job.is_timed_out() {
        router.settings.max_passes = 0;
        router.run_batch_loop(board);
        router.settings.max_passes = settings.max_passes;
    }

    router.connection_router.database.finish_autoroute(board);

    let optimizer = (settings.optimizer_enabled && !job.is_timed_out()).then(|| {
        let deadline = (!settings.deterministic)
            .then(|| Instant::now() + started.elapsed().max(MIN_OPTIMIZER_TIME));

        BatchOptimizer::new(board, settings, Arc::clone(&job))
            .with_deadline(deadline)
            .run_batch_loop(board)
    });

    if router_enabled && !settings.deterministic {
        repair_new_violations(board, settings, &job, router.passes);
    }

    if !exit_stub_items.is_empty() {
        exit_stubs::release(board, &exit_stub_items);
    }

    if settings.enabled && settings.max_passes > 0 {
        remove_dangling_copper(board);
    }

    if settings.max_bend_angle > 0.0 && settings.max_bend_angle <= 45.0 {
        crate::chamfer::chamfer_right_angles(board);
    }

    if router_enabled && !settings.deterministic {
        board.split_traces_at_junctions();
    }

    job.checkpoint(board, RoutePhase::Done, router.passes);

    RoutingSummary {
        stop_reason: if job.is_cancelled() {
            Some(StopReason::Cancelled)
        } else {
            router.last_stop_reason
        },
        strategy: router.strategy_name,
        passes: router.passes,
        optimizer,
    }
}

fn repair_new_violations(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    job: &Arc<JobBudget>,
    passes: i32,
) {
    let Some(baseline) = board.clearance_baseline.clone() else {
        return;
    };

    let mut repair = settings.clone();
    repair.max_passes = REPAIR_PASSES;
    repair.job_timeout_seconds = REPAIR_SECONDS;
    repair.fanout_enabled = false;
    repair.start_ripup_costs = repair.start_ripup_costs.saturating_mul(passes.max(1));
    let budget = Arc::new(JobBudget::new(&repair, None));

    for _ in 0..REPAIR_ROUNDS {
        if job.is_cancelled() || budget.is_timed_out() {
            return;
        }

        let violations = all_clearance_violations(board);
        let before = board.clone();

        for violation in baseline.new_or_changed(&before, &violations) {
            if budget.is_timed_out() {
                break;
            }

            remove_cheaper_side(board, violation);
        }

        if board.items().count() == before.items().count() {
            return;
        }

        BatchAutorouter::new(
            board,
            repair.clone(),
            !settings.fanout_enabled,
            Arc::clone(&budget),
        )
        .run_batch_loop(board);

        let improved = Outcome::of("repair", board)
            .0
            .rank(&Outcome::of("repair", &before).0)
            .is_lt();

        if !improved {
            *board = before;

            return;
        }
    }
}

fn remove_cheaper_side(board: &mut BasicBoard, violation: &ClearanceViolation) {
    let sides = [&violation.first_item, &violation.second_item];

    if sides.iter().any(|side| board.item(side.id).is_none()) {
        return;
    }

    let cheaper = sides
        .into_iter()
        .filter(|side| side.is_routable())
        .map(|side| {
            let mut without = board.clone();
            without.remove_item(side.id);

            (incomplete_count(&without), without)
        })
        .min_by_key(|(open, _)| *open);

    if let Some((_, without)) = cheaper {
        *board = without;
    }
}

fn build_racers(
    settings: &RouterSettings,
    board: &BasicBoard,
    alternates: Vec<BasicBoard>,
    job: &Arc<JobBudget>,
    stop: &Arc<AtomicBool>,
) -> (Vec<(BatchAutorouter, Option<BasicBoard>)>, Arc<TailWatch>) {
    let variants = race_variants(settings, board);
    let neck = Strategy::find("continue-auto-neck")
        .filter(|s| !applicable(&[*s], settings, false).is_empty());
    let mut spare = alternates.into_iter();
    let tail = Arc::new(TailWatch {
        racers: variants.len(),
        survivors: AtomicUsize::new(variants.len()),
        entry_open: incomplete_count(board),
        crowded_since: (variants.len() > available_cores()).then(Instant::now),
        ..TailWatch::default()
    });
    let racers = variants
        .into_iter()
        .enumerate()
        .map(|(rank, (mut variant, forward, mut name))| {
            let start = if name.starts_with("shuffle-") {
                spare.next()
            } else {
                None
            };

            if start.is_some() {
                variant = settings.clone();
                variant.autoroute_max_threads = 1;

                if let Some(neck) = neck {
                    neck.apply(&mut variant);
                }

                name = format!("alternate-{rank}");
            }

            let control = RaceControl {
                parent: Arc::clone(job),
                stop: Arc::clone(stop),
                forward,
                tail: Some(Arc::clone(&tail)),
                rank,
            };
            let budget = Arc::new(JobBudget::new(&variant, Some(Arc::new(control))));

            let remove = !variant.fanout_enabled;

            let source = start.as_ref().unwrap_or(board);
            let mut racer = BatchAutorouter::new(source, variant, remove, budget);
            racer.strategy_name = Some(name);

            (racer, start)
        })
        .collect();

    (racers, tail)
}

#[derive(Default)]
pub struct TailWatch {
    reached: Mutex<Option<Instant>>,
    settled: Mutex<Vec<BTreeSet<i32>>>,
    racers: usize,
    entry_open: i32,
    crowded_since: Option<Instant>,
    slow: AtomicBool,
    lead_finished_a_pass: AtomicBool,
    survivors: AtomicUsize,
    last_drop: Mutex<Option<Instant>>,
    best_open: Mutex<Option<i32>>,
    lead_passed: AtomicBool,
}

impl TailWatch {
    fn wait_for_lead(&self, started: Instant, stop: &AtomicBool) {
        while !self.lead_passed.load(AtomicOrdering::Relaxed)
            && !stop.load(AtomicOrdering::Relaxed)
            && started.elapsed() < LEAD_HEAD_START
        {
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn dropped(&self, rank: usize) -> bool {
        if rank != LEAD_RACER && memory_low() {
            self.drop_one_racer();
        }

        if self.is_slow() {
            self.survivors.store(1, AtomicOrdering::Relaxed);
        }

        rank >= self.survivors.load(AtomicOrdering::Relaxed)
    }

    fn is_slow(&self) -> bool {
        let limit = if self.lead_finished_a_pass.load(AtomicOrdering::Relaxed) {
            SLOW_RACE_TIME
        } else {
            SLOW_FIRST_PASS_TIME
        };

        if self.crowded_since.is_some_and(|t| t.elapsed() >= limit) {
            self.slow.store(true, AtomicOrdering::Relaxed);
        }

        self.slow.load(AtomicOrdering::Relaxed)
    }

    fn drop_one_racer(&self) {
        let Ok(mut last) = self.last_drop.try_lock() else {
            return;
        };
        let now = Instant::now();

        if last.is_some_and(|t| now - t < MEMORY_DROP_INTERVAL) {
            return;
        }

        *last = Some(now);
        let _ = self
            .survivors
            .try_update(AtomicOrdering::Relaxed, AtomicOrdering::Relaxed, |n| {
                (n > 1).then(|| n - 1)
            });
    }

    fn improves(&self, open: i32) -> bool {
        let mut best = self
            .best_open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let better = best.is_none_or(|b| open < b);

        if better {
            *best = Some(open);
        }

        better
    }

    fn observe(&self, open: i32) {
        if open > 0 && open <= TAIL_OPEN_LIMIT && open < self.entry_open {
            self.reached
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(Instant::now);
        }
    }

    fn settle(&self, open: &BTreeSet<i32>) -> bool {
        if open.is_empty() {
            return false;
        }

        let mut settled = self.settled.lock().unwrap_or_else(PoisonError::into_inner);
        settled.push(open.clone());

        settled.iter().filter(|s| *s == open).count() * 2 >= self.racers
    }

    fn deadline(&self, started: Instant) -> Option<Instant> {
        if self.is_slow() {
            return None;
        }

        let reached = *self.reached.lock().unwrap_or_else(PoisonError::into_inner);

        reached.map(|t| t + (t.saturating_duration_since(started) / 2).max(MIN_TAIL_GRACE))
    }
}

struct RaceControl {
    parent: Arc<JobBudget>,
    stop: Arc<AtomicBool>,
    forward: bool,
    tail: Option<Arc<TailWatch>>,
    rank: usize,
}

impl JobControl for RaceControl {
    fn cancel_requested(&self) -> bool {
        self.stop.load(AtomicOrdering::Relaxed)
            || self.parent.interrupts_search()
            || self.tail.as_ref().is_some_and(|t| t.dropped(self.rank))
    }

    fn settled(&self, open: &BTreeSet<i32>) -> bool {
        let settled = self.tail.as_ref().is_some_and(|t| t.settle(open));

        if settled {
            self.stop.store(true, AtomicOrdering::Relaxed);
        }

        settled
    }

    fn checkpoint(&self, board: &BasicBoard, phase: RoutePhase, pass: i32) {
        let mut best = false;

        if phase == RoutePhase::Autoroute
            && let Some(tail) = &self.tail
        {
            if self.rank == LEAD_RACER {
                tail.lead_finished_a_pass
                    .fetch_or(pass > 1, AtomicOrdering::Relaxed);
                tail.lead_passed.fetch_or(pass > 2, AtomicOrdering::Relaxed);
            }

            let open = incomplete_count(board);
            tail.observe(open);
            best = tail.improves(open);
        }

        if self.forward || best {
            self.parent.checkpoint(board, phase, pass);
        }
    }

    fn progress(&self, board: &BasicBoard) {
        if self.forward {
            self.parent.progress(board);
        }
    }

    fn candidate(&self, board: &BasicBoard) {
        self.parent.candidate(board);
    }

    fn races_alone(&self) -> bool {
        self.tail
            .as_ref()
            .is_some_and(|t| t.dropped(LEAD_RACER + 1))
    }

    fn rival_running(&self) -> bool {
        self.parent.rival_running()
    }
}

struct SpareTime {
    parent: Arc<JobBudget>,
}

impl JobControl for SpareTime {
    fn cancel_requested(&self) -> bool {
        !self.parent.rival_running() || self.parent.interrupts_search()
    }

    fn checkpoint(&self, board: &BasicBoard, phase: RoutePhase, pass: i32) {
        self.parent.checkpoint(board, phase, pass);
    }

    fn progress(&self, board: &BasicBoard) {
        self.parent.progress(board);
    }

    fn candidate(&self, board: &BasicBoard) {
        self.parent.candidate(board);
    }

    fn races_alone(&self) -> bool {
        true
    }
}

fn available_cores() -> usize {
    thread::available_parallelism().map_or(1, NonZeroUsize::get)
}

fn race_variants(
    settings: &RouterSettings,
    board: &BasicBoard,
) -> Vec<(RouterSettings, bool, String)> {
    let threads = available_cores();

    if settings.deterministic || settings.autoroute_max_threads != 0 || threads < 2 {
        return Vec::new();
    }

    let mut variants = [(threads - 1).max(2), 1]
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            let mut variant = settings.clone();
            variant.autoroute_max_threads = n;

            (variant, i == LEAD_RACER, format!("default-{n}-threads"))
        })
        .collect::<Vec<_>>();
    let fanout_runs = settings.fanout_enabled && !smd_pins(board).is_empty();
    let strategies = parse_strategies(&settings.fallback_strategies);

    for strategy in applicable(&strategies, settings, fanout_runs) {
        if !strategy.continue_best {
            let mut variant = settings.clone();
            strategy.apply(&mut variant);
            variant.autoroute_max_threads = 1;
            variants.push((variant, false, strategy.name.to_string()));
        }
    }

    for seed in 1..settings.multi_start {
        let mut variant = settings.clone();
        variant.autoroute_max_threads = 1;
        variant.shuffle_seed = settings.shuffle_seed * 1000 + seed as u64;
        variants.push((variant, false, format!("shuffle-{seed}")));
    }

    variants
}

fn autoroute(
    board: &mut BasicBoard,
    mut router: BatchAutorouter,
    alternatives: bool,
) -> BatchAutorouter {
    let settings = router.settings.clone();
    let mut strategies = parse_strategies(&settings.fallback_strategies);
    let fallback = !strategies.is_empty();
    let input = strategies
        .iter()
        .any(|s| !s.continue_best)
        .then(|| board.clone());
    let started = Instant::now();
    router.run_batch_loop(board);
    let default_time = started.elapsed();

    if !alternatives && !router.job.races_alone() {
        strategies.retain(|s| s.continue_best);
    }

    if fallback && !router.job.is_cancelled() && !router.job.settled(&open_nets(board)) {
        let mut runner = FallbackRunner {
            settings: &settings,
            job: Arc::clone(&router.job),
            next_id: 0,
            pass_loop_starts: HashSet::new(),
            default_time,
        };
        router = runner.run(board, router, &strategies, input.as_ref());
    }

    router
}

fn race(
    board: &mut BasicBoard,
    racers: Vec<(BatchAutorouter, Option<BasicBoard>)>,
    stop: &AtomicBool,
    tail: &TailWatch,
) -> (BatchAutorouter, bool, Vec<BasicBoard>) {
    let winner = OnceLock::new();
    let started = Instant::now();
    let (done, finishes) = mpsc::channel();
    let (cut, mut finished) = thread::scope(|scope| {
        let handles = racers
            .into_iter()
            .enumerate()
            .map(|(i, (racer, start))| {
                let shared = &*board;
                let winner = &winner;
                let done = done.clone();

                scope.spawn(move || {
                    if i != LEAD_RACER {
                        tail.wait_for_lead(started, stop);
                    }

                    let mut copy = start.unwrap_or_else(|| shared.clone());

                    let racer = autoroute(&mut copy, racer, false);
                    let cancelled = racer.job.is_cancelled();

                    if cancelled && tail.dropped(i) && incomplete_count(&copy) > TAIL_OPEN_LIMIT {
                        let _ = done.send(None);

                        return None;
                    }

                    let (outcome, _) = Outcome::of("race", &copy);

                    if outcome.is_complete_and_clean() && winner.set(i).is_ok() {
                        stop.store(true, AtomicOrdering::Relaxed);
                    }

                    let open = (!cancelled).then(|| open_nets(&copy));
                    let _ = done.send(Some(open));

                    Some((i, outcome, copy, racer))
                })
            })
            .collect::<Vec<_>>();

        drop(done);
        let cut = cut_stragglers(&finishes, handles.len(), started, stop, tail);
        let finished = handles
            .into_iter()
            .filter_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect::<Vec<_>>();

        (cut, finished)
    });

    let pick = winner
        .get()
        .and_then(|&w| finished.iter().position(|f| f.0 == w))
        .unwrap_or_else(|| {
            (0..finished.len())
                .min_by(|&a, &b| finished[a].1.rank(&finished[b].1))
                .unwrap_or_default()
        });
    let (_, _, copy, racer) = finished.swap_remove(pick);
    let mut seen = vec![open_nets(&copy)];
    *board = copy;
    stop.store(false, AtomicOrdering::Relaxed);
    finished.sort_by(|a, b| a.1.rank(&b.1));

    let alternates = finished
        .into_iter()
        .filter(|f| f.1.unrouted <= TAIL_OPEN_LIMIT)
        .filter_map(|(_, _, copy, _)| {
            let open = open_nets(&copy);

            if seen.contains(&open) {
                return None;
            }

            seen.push(open);

            Some(copy)
        })
        .collect();

    (racer, cut && winner.get().is_none(), alternates)
}

fn open_nets(board: &BasicBoard) -> BTreeSet<i32> {
    all_airlines(board).iter().map(|l| l.net).collect()
}

fn cut_stragglers(
    finishes: &mpsc::Receiver<Option<Option<BTreeSet<i32>>>>,
    mut total: usize,
    started: Instant,
    stop: &AtomicBool,
    tail: &TailWatch,
) -> bool {
    let mut count = 0;
    let mut deadline: Option<Instant> = None;
    let mut shared: Option<BTreeSet<i32>> = None;
    let mut agreed = true;

    while count < total {
        let tail_deadline = tail.deadline(started);
        let wait = [deadline, tail_deadline]
            .into_iter()
            .flatten()
            .min()
            .map_or(TAIL_POLL, |d| {
                d.saturating_duration_since(Instant::now()).min(TAIL_POLL)
            });

        match finishes.recv_timeout(wait) {
            Ok(None) => total -= 1,
            Ok(Some(open)) => {
                count += 1;

                match open {
                    Some(o) if !o.is_empty() && shared.as_ref().is_none_or(|s| *s == o) => {
                        shared = Some(o);
                    }
                    _ => agreed = false,
                }

                if deadline.is_none() && count * 2 >= total {
                    if agreed {
                        stop.store(true, AtomicOrdering::Relaxed);

                        return false;
                    }

                    deadline = Some(Instant::now() + started.elapsed() / 2);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = Instant::now();

                if tail_deadline.is_some_and(|d| now >= d) {
                    stop.store(true, AtomicOrdering::Relaxed);

                    return true;
                }

                if deadline.is_some_and(|d| now >= d) {
                    stop.store(true, AtomicOrdering::Relaxed);

                    return false;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }

    false
}

fn perturbed(settings: &RouterSettings, residual_rounds: u32) -> RouterSettings {
    let mut next = settings.clone();

    if residual_rounds > 0 {
        let level = residual_rounds + FIRST_RESIDUAL_LEVEL - 1;
        next.via_costs = settings.via_costs * (1 + level as i32);
        next.shuffle_seed = settings.shuffle_seed + u64::from(level);
    }

    next
}
