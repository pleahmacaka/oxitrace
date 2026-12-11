// ported from: autoroute/pipeline/BatchOptimizer.java, autoroute/pipeline/BatchAutorouter.java

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet, StopConnectionOption, insert_into};
use oxitrace_geometry::FloatPoint;
use oxitrace_geometry::java;

use super::batch_autorouter::{BatchAutorouter, JobBudget, RoutePhase, has_ignored_nets};
use crate::board_statistics::{BoardStatistics, Bounds, OptimizerMetrics, bounds};
use crate::item_route_result::ItemRouteResult;
use crate::net_incompletes::{incomplete_count, incomplete_nets};
use crate::settings::RouterSettings;
use crate::step_slider::{clear_transient_autoroute_state, slide_steps};

#[derive(Clone, Copy, Debug, Default)]
pub struct OptimizerSummary {
    pub passes: i32,
    pub items_optimized: i32,
    pub skipped_by_preflight: bool,
}

const GREEDY_MIN_TIME: Duration = Duration::from_secs(2);
const GREEDY_MAX_TIME: Duration = Duration::from_secs(60);
const GREEDY_MAX_REJECTIONS: i32 = 10;

struct PassTally {
    winner: Option<ItemRouteResult>,
    improved: Vec<ItemRouteResult>,
    results: Vec<ItemRouteResult>,
    consecutive_failures: i32,
    max_consecutive_failures: i32,
    consumed: i32,
    stopped: bool,
}

impl PassTally {
    fn new(max_consecutive_failures: i32) -> PassTally {
        PassTally {
            winner: None,
            improved: Vec::new(),
            results: Vec::new(),
            consecutive_failures: 0,
            max_consecutive_failures,
            consumed: 0,
            stopped: false,
        }
    }

    fn consume(&mut self, result: ItemRouteResult) -> bool {
        self.consumed += 1;
        self.results.push(result.clone());

        if result.improved() {
            self.consecutive_failures = 0;
            self.improved.push(result.clone());

            if self.winner.as_ref().is_none_or(|w| result.improved_over(w)) {
                self.winner = Some(result);
            }

            return true;
        }

        self.consecutive_failures += 1;

        self.max_consecutive_failures <= 0
            || self.consecutive_failures < self.max_consecutive_failures
    }
}

pub struct BatchOptimizer<'a> {
    settings: &'a RouterSettings,
    job: Arc<JobBudget>,
    bounds: Bounds,
    use_increased_ripup_costs: bool,
    min_cumulative_trace_length: f64,
    total_items_optimized: i32,
    deadline: Option<Instant>,
    last_evaluation: Duration,
    previous_results: Vec<ItemRouteResult>,
}

impl<'a> BatchOptimizer<'a> {
    pub fn new(board: &BasicBoard, settings: &'a RouterSettings, job: Arc<JobBudget>) -> Self {
        BatchOptimizer {
            settings,
            job,
            bounds: bounds(board),
            use_increased_ripup_costs: false,
            min_cumulative_trace_length: 0.0,
            total_items_optimized: 0,
            deadline: None,
            last_evaluation: Duration::ZERO,
            previous_results: Vec::new(),
        }
    }

    pub fn with_deadline(mut self, deadline: Option<Instant>) -> Self {
        self.deadline = deadline;

        self
    }

    fn statistics(&self, board: &BasicBoard) -> BoardStatistics {
        BoardStatistics::new(board, self.bounds)
    }

    fn is_stop_requested(&self) -> bool {
        self.job.is_timed_out() || self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    pub fn run_batch_loop(&mut self, board: &mut BasicBoard) -> OptimizerSummary {
        let optimizer = &self.settings.optimizer;
        self.use_increased_ripup_costs = true;
        let initial = self.statistics(board);

        if self.preflight_guard_trips(board, &initial) {
            self.slide_steps(board);

            return OptimizerSummary {
                skipped_by_preflight: true,
                ..OptimizerSummary::default()
            };
        }

        let mut best_board = board.deep_copy();
        let mut best_score = initial.optimizer_rank();
        let mut best_incomplete = initial.incomplete_count;
        let mut best_violations = initial.violation_count;
        let threshold = effective_improvement_threshold(self.settings);
        let mut current_pass = 0;
        let mut passes_without_gain = 0;

        while (optimizer.max_passes <= 0 || current_pass < optimizer.max_passes)
            && self.total_items_optimized < optimizer.max_items
            && !self.is_stop_requested()
            && !self.next_pass_misses_deadline()
        {
            current_pass += 1;
            self.job
                .checkpoint(board, RoutePhase::Optimize, current_pass);

            if self.job.is_cancelled() {
                break;
            }

            let score_before = self.statistics(board).optimizer_rank();
            self.opt_route_pass(board, current_pass, current_pass % 2 != 0);

            if self.is_stop_requested() {
                break;
            }

            let pass_stats = self.statistics(board);
            let score_after = pass_stats.optimizer_rank();
            let rejected = pass_stats.incomplete_count > best_incomplete
                || pass_stats.violation_count > best_violations
                || score_after.partial_cmp(&best_score) != Some(std::cmp::Ordering::Greater);

            if rejected {
                *board = best_board.deep_copy();
            } else {
                best_score = score_after;
                best_incomplete = pass_stats.incomplete_count;
                best_violations = pass_stats.violation_count;
                best_board = board.deep_copy();
            }

            let (effective_after, connections_open) = if rejected {
                (best_score, best_incomplete > 0)
            } else {
                (score_after, pass_stats.incomplete_count > 0)
            };
            let pass_had_gain = !rejected && score_after > score_before;
            let score_improvement = if self.use_increased_ripup_costs && !pass_had_gain {
                passes_without_gain += 1;
                self.use_increased_ripup_costs = optimizer.keep_increased_ripup_costs;

                if optimizer.keep_increased_ripup_costs && passes_without_gain >= 2 {
                    break;
                }

                None
            } else {
                passes_without_gain = 0;

                Some(stop_rule_percent(
                    score_before,
                    effective_after,
                    connections_open,
                ))
            };

            if let Some(improvement) = score_improvement
                && threshold > 0.0
                && improvement < f64::from(threshold)
            {
                break;
            }
        }

        let end = self.statistics(board);

        if end.optimizer_rank() < best_score
            || end.incomplete_count > best_incomplete
            || end.violation_count > best_violations
        {
            *board = best_board.deep_copy();
        }

        self.slide_steps(board);

        OptimizerSummary {
            passes: current_pass,
            items_optimized: self.total_items_optimized,
            skipped_by_preflight: false,
        }
    }

    fn next_pass_misses_deadline(&self) -> bool {
        self.deadline
            .is_some_and(|d| d.saturating_duration_since(Instant::now()) < self.last_evaluation)
    }

    fn slide_steps(&self, board: &mut BasicBoard) {
        if self.settings.optimizer.step_slide_enabled && !self.job.is_timed_out() {
            slide_steps(board, self.settings.trace_pull_tight_accuracy);
        }
    }

    fn preflight_guard_trips(&self, board: &BasicBoard, stats: &BoardStatistics) -> bool {
        if !self.settings.optimizer.enable_preflight_guards {
            return false;
        }

        let initial_score = stats.optimizer_score();
        let min_length = stats.bounds.min_trace_length_mm;
        let length = stats.trace_length_mm;
        let within = |factor: f32| min_length > 0.0 && length <= min_length * factor;

        if stats.via_count == 0 && (initial_score >= 950.0 || within(1.05)) {
            return true;
        }

        initial_score >= 995.0
            || (within(1.02) && stats.via_count <= stats.bounds.min_via_count)
            || (within(1.05) && all_vias_are_mandatory_layer_transitions(board))
    }

    fn opt_route_pass(
        &mut self,
        board: &mut BasicBoard,
        pass_no: i32,
        with_preferred_directions: bool,
    ) {
        let pass_started = Instant::now();
        let optimizer = &self.settings.optimizer;
        self.min_cumulative_trace_length = f64::from(self.statistics(board).total_weighted_length);
        let mut candidates = prioritized(
            sorted_route_items(board),
            std::mem::take(&mut self.previous_results),
            optimizer.prioritized,
        );

        if optimizer.max_items > 0 {
            let remaining = optimizer.max_items - self.total_items_optimized;

            if remaining <= 0 {
                return;
            }

            candidates.truncate(remaining as usize);
        }

        if candidates.is_empty() {
            return;
        }

        let patience = optimizer.patience;
        let max_consecutive_failures = if pass_no == 1 {
            optimizer
                .max_consecutive_failures_pass1
                .unwrap_or_else(|| patience.default_max_consecutive_failures_pass1())
        } else {
            optimizer
                .max_consecutive_failures
                .unwrap_or_else(|| patience.default_max_consecutive_failures())
        };
        let baseline_metrics = OptimizerMetrics::of(board);
        let mut tally = PassTally::new(max_consecutive_failures);
        let threads = self.thread_count().min(candidates.len());

        if threads <= 1 {
            for &item_id in &candidates {
                if self.is_stop_requested() {
                    tally.stopped = true;
                    break;
                }

                let (result, _) = self.candidate(
                    board,
                    item_id,
                    with_preferred_directions,
                    &baseline_metrics,
                    false,
                );

                if !tally.consume(result) {
                    break;
                }
            }
        } else {
            self.evaluate_in_parallel(
                board,
                &candidates,
                threads,
                with_preferred_directions,
                &baseline_metrics,
                &mut tally,
            );
        }

        self.last_evaluation = pass_started.elapsed();
        self.total_items_optimized += tally.consumed;
        self.previous_results = std::mem::take(&mut tally.results);
        let stopped = tally.stopped;

        let Some(winner) = tally.winner.filter(|w| !stopped && w.improved()) else {
            return;
        };
        let (replay, replay_board) = self.candidate(
            board,
            winner.item_id(),
            with_preferred_directions,
            &baseline_metrics,
            true,
        );

        let Some(replay_board) = replay_board.filter(|_| {
            replay.compare_to(&winner) == 0
                && replay.improvement_percentage() == winner.improvement_percentage()
                && replay.improved()
        }) else {
            return;
        };
        *board = replay_board;

        if !self.settings.deterministic {
            let budget = pass_started
                .elapsed()
                .clamp(GREEDY_MIN_TIME, GREEDY_MAX_TIME);
            self.greedy_phase(
                board,
                tally.improved,
                &winner,
                with_preferred_directions,
                budget,
            );
        }
    }

    fn greedy_phase(
        &mut self,
        board: &mut BasicBoard,
        mut improved: Vec<ItemRouteResult>,
        winner: &ItemRouteResult,
        with_preferred_directions: bool,
        budget: Duration,
    ) {
        improved.retain(|r| r.item_id() != winner.item_id());
        improved.sort_by(|a, b| a.compare_to(b).cmp(&0));
        let started = Instant::now();
        let mut rejected_in_row = 0;

        for candidate in improved {
            if rejected_in_row >= GREEDY_MAX_REJECTIONS
                || started.elapsed() > budget
                || self.is_stop_requested()
            {
                break;
            }

            if board.item(candidate.item_id()).is_none() {
                continue;
            }

            let metrics = OptimizerMetrics::of(board);
            self.min_cumulative_trace_length = f64::from(metrics.total_weighted_length);
            let (result, next) = self.candidate(
                board,
                candidate.item_id(),
                with_preferred_directions,
                &metrics,
                true,
            );

            let rank =
                |b: &BasicBoard| BoardStatistics::without_checks(b, self.bounds).optimizer_rank();

            match next {
                Some(next) if result.improved() && rank(&next) > rank(board) => {
                    *board = next;
                    rejected_in_row = 0;
                }
                _ => rejected_in_row += 1,
            }
        }
    }

    fn thread_count(&self) -> usize {
        match self.settings.optimizer.max_threads {
            0 if self.settings.deterministic => 1,
            0 => thread::available_parallelism().map_or(1, NonZeroUsize::get),
            n => n,
        }
    }

    fn evaluate_in_parallel(
        &self,
        board: &BasicBoard,
        candidates: &[i32],
        threads: usize,
        with_preferred_directions: bool,
        baseline_metrics: &OptimizerMetrics,
        tally: &mut PassTally,
    ) {
        let next = AtomicUsize::new(0);
        let done = AtomicBool::new(false);
        let (sender, results) = mpsc::channel::<(usize, ItemRouteResult)>();

        thread::scope(|scope| {
            for _ in 0..threads {
                let baseline = board.deep_copy();
                let sender = sender.clone();
                let (next, done) = (&next, &done);

                scope.spawn(move || {
                    while !done.load(Ordering::Relaxed) {
                        let index = next.fetch_add(1, Ordering::Relaxed);

                        let Some(&item_id) = candidates.get(index) else {
                            break;
                        };

                        let (result, _) = self.candidate(
                            &baseline,
                            item_id,
                            with_preferred_directions,
                            baseline_metrics,
                            false,
                        );

                        if sender.send((index, result)).is_err() {
                            break;
                        }
                    }
                });
            }

            drop(sender);

            let mut waiting = BTreeMap::new();
            let mut expected = 0;

            'consume: for (index, result) in &results {
                waiting.insert(index, result);

                while let Some(result) = waiting.remove(&expected) {
                    expected += 1;

                    if self.is_stop_requested() {
                        tally.stopped = true;
                        break 'consume;
                    }

                    if !tally.consume(result) {
                        break 'consume;
                    }
                }
            }

            done.store(true, Ordering::Relaxed);
        });
    }

    fn candidate(
        &self,
        baseline_board: &BasicBoard,
        item_id: i32,
        with_preferred_directions: bool,
        baseline_metrics: &OptimizerMetrics,
        keep_board: bool,
    ) -> (ItemRouteResult, Option<BasicBoard>) {
        if self.is_stop_requested() {
            return (ItemRouteResult::unrouted(item_id), None);
        }

        let mut worker = baseline_board.deep_copy();
        worker.generate_snapshot();
        let Some(item) = worker.item(item_id).cloned() else {
            return (ItemRouteResult::unrouted(item_id), None);
        };
        let result = self.opt_route_item_on_board(
            &mut worker,
            &item,
            with_preferred_directions,
            baseline_metrics,
        );

        if !(result.improved() && keep_board) {
            return (result, None);
        }

        worker.pop_snapshot();
        clear_transient_autoroute_state(&mut worker);

        (result, Some(worker))
    }

    fn opt_route_item_on_board(
        &self,
        board: &mut BasicBoard,
        item: &Arc<Item>,
        with_preferred_directions: bool,
        metrics_before: &OptimizerMetrics,
    ) -> ItemRouteResult {
        let optimizer = &self.settings.optimizer;
        let baseline = if self.min_cumulative_trace_length > 0.0 {
            self.min_cumulative_trace_length
        } else {
            f64::from(metrics_before.total_weighted_length)
        };

        if has_ignored_nets(board, item) {
            return ItemRouteResult::unrouted(item.id);
        }

        let incomplete_before = incomplete_count(board);
        let mut nets_left_unrouted = incomplete_nets(board);

        for net in &item.net_numbers {
            nets_left_unrouted.remove(net);
        }

        let mut ripped_items = ItemSet::new();
        insert_into(&mut ripped_items, item);

        if item.trace().is_some() {
            for contacts in [
                item.trace_start_contacts(board),
                item.trace_end_contacts(board),
            ] {
                if contacts
                    .values()
                    .all(|c| !c.is_user_fixed() && c.trace().is_some())
                {
                    ripped_items.extend(contacts);
                }
            }
        }

        let mut ripped_connections = ItemSet::new();

        for ripped in ripped_items.values() {
            ripped_connections.extend(ripped.connection_items(board, StopConnectionOption::None));
        }

        if ripped_connections
            .values()
            .any(|i| i.is_user_fixed() || has_ignored_nets(board, i))
        {
            return ItemRouteResult::unrouted(item.id);
        }

        board.remove_items(&ripped_connections);

        for &net in &item.net_numbers {
            board.combine_traces(net);
        }

        let mut ripup_costs = self.settings.start_ripup_costs;

        if self.use_increased_ripup_costs {
            ripup_costs *= optimizer.additional_ripup_cost_factor_at_start;
        }

        if item.trace().is_some() {
            ripup_costs =
                java::round(f64::from(optimizer.trace_ripup_cost_factor) * f64::from(ripup_costs))
                    as i32;
        }

        let mut router = BatchAutorouter::for_optimizing_item(
            board,
            self.settings.clone(),
            with_preferred_directions,
            ripup_costs,
            Arc::clone(&self.job),
        );
        router.nets_left_unrouted = nets_left_unrouted;
        let mut still_unrouted_items = true;
        let mut pass_no = 1;

        while still_unrouted_items
            && !router.is_stop_requested()
            && pass_no <= optimizer.max_autoroute_passes
        {
            still_unrouted_items = router.run_single_thread(board, pass_no);
            pass_no += 1;
        }

        router.remove_tails(board, StopConnectionOption::None);
        router.connection_router.database.finish_autoroute(board);

        let metrics_after = OptimizerMetrics::of(board);
        let mut result = ItemRouteResult::new(
            item.id,
            metrics_before.via_count,
            metrics_after.via_count,
            baseline,
            f64::from(metrics_after.total_weighted_length),
            incomplete_before,
            incomplete_count(board),
        );
        let improved = !self.is_stop_requested() && result.improved();
        result.update_improved(improved);

        result
    }
}

fn effective_improvement_threshold(settings: &RouterSettings) -> f32 {
    let default = settings.optimizer.patience.default_improvement_threshold();

    match settings.optimizer.improvement_threshold {
        None => default,
        Some(t) if t.is_nan() || t.is_infinite() || t < 0.0 => default,
        Some(t) if t > 0.0 && t < 0.1 => t * 100.0,
        Some(t) => t,
    }
}

fn score_improvement_percent(before: f32, after: f32) -> f64 {
    let difference = f64::from(after - before);
    let fraction = if before > 0.0 {
        difference / f64::from(before)
    } else {
        difference / (1000.0 - f64::from(before))
    };

    fraction * 100.0
}

fn stop_rule_percent(before: f32, after: f32, connections_open: bool) -> f64 {
    if connections_open && before <= 0.0 {
        0.0
    } else {
        score_improvement_percent(before, after)
    }
}

fn all_vias_are_mandatory_layer_transitions(board: &BasicBoard) -> bool {
    let vias: Vec<&Arc<Item>> = board.items().filter(|i| i.is_via()).collect();

    if vias.is_empty() {
        return false;
    }

    let mut examined = 0;

    for via in vias {
        if via.is_user_fixed() {
            continue;
        }

        examined += 1;

        let Some(&net) = via.net_numbers.first() else {
            return false;
        };
        let mut smd_pin_layers = Vec::new();

        for item in connected_set_stopping_at_planes(board, via, net).values() {
            match &item.kind {
                ItemKind::Pin(_) => {
                    let first = item.first_layer(board);

                    if first != item.last_layer(board) {
                        return false;
                    }

                    smd_pin_layers.push(first);
                }
                ItemKind::Via(_) if item.id != via.id => return false,
                ItemKind::Via(_) | ItemKind::PolylineTrace(_) => {}
                _ => return false,
            }
        }

        if smd_pin_layers.len() < 2 || smd_pin_layers.iter().all(|&l| l == smd_pin_layers[0]) {
            return false;
        }
    }

    examined > 0
}

fn connected_set_stopping_at_planes(board: &BasicBoard, start: &Arc<Item>, net: i32) -> ItemSet {
    let mut result = ItemSet::new();
    insert_into(&mut result, start);
    let mut to_visit = vec![Arc::clone(start)];

    while let Some(current) = to_visit.pop() {
        for contact in current.normal_contacts(board).into_values() {
            if contact.is_conduction_area() && contact.component_id <= 0 {
                continue;
            }

            if net > 0 && !contact.contains_net(net) {
                continue;
            }

            if !result.contains_key(&contact.key()) {
                insert_into(&mut result, &contact);
                to_visit.push(contact);
            }
        }
    }

    result
}

fn prioritized(items: Vec<i32>, results: Vec<ItemRouteResult>, enabled: bool) -> Vec<i32> {
    if !enabled || results.is_empty() {
        return items;
    }

    let mut known: BTreeMap<i32, ItemRouteResult> =
        results.into_iter().map(|r| (r.item_id(), r)).collect();
    let mut ranked = Vec::new();
    let mut rest = Vec::new();

    for id in items {
        match known.remove(&id) {
            Some(result) => ranked.push(result),
            None => rest.push(id),
        }
    }

    ranked.sort_by(|a, b| a.compare_to(b).cmp(&0));

    ranked
        .iter()
        .map(ItemRouteResult::item_id)
        .chain(rest)
        .collect()
}

fn sorted_route_items(board: &BasicBoard) -> Vec<i32> {
    let mut result = Vec::new();
    let mut min_coor = FloatPoint::new(f64::from(i32::MIN), f64::from(i32::MIN));
    let mut min_layer = -1;

    loop {
        let mut found = None;
        let mut current_min_coor = FloatPoint::new(f64::from(i32::MAX), f64::from(i32::MAX));
        let mut current_min_layer = i32::MAX;
        let after_previous = |coor: FloatPoint, layer: i32| {
            coor.x > min_coor.x
                || coor.x == min_coor.x
                    && (coor.y > min_coor.y || coor.y == min_coor.y && layer > min_layer)
        };
        let before_current = |coor: FloatPoint, layer: i32, min: FloatPoint, min_layer: i32| {
            coor.x < min.x
                || coor.x == min.x && (coor.y < min.y || coor.y == min.y && layer < min_layer)
        };

        for via in board.items().filter(|i| i.is_via()) {
            if via.is_user_fixed() || has_ignored_nets(board, via) {
                continue;
            }

            let Some(center) = via.drill_center(board) else {
                continue;
            };
            let center = center.to_float();
            let layer = via.first_layer(board);

            if after_previous(center, layer)
                && before_current(center, layer, current_min_coor, current_min_layer)
            {
                current_min_coor = center;
                current_min_layer = layer;
                found = Some(via.id);
            }
        }

        for trace_item in board.items() {
            let Some(trace) = trace_item.trace() else {
                continue;
            };

            if trace_item.is_shove_fixed() || has_ignored_nets(board, trace_item) {
                continue;
            }

            let first = trace.first_corner().to_float();
            let last = trace.last_corner().to_float();
            let compare = if first.x < last.x || first.x == last.x && first.y < last.y {
                last
            } else {
                first
            };
            let layer = trace.layer;

            if after_previous(compare, layer)
                && before_current(compare, layer, current_min_coor, current_min_layer)
                && !trace_item
                    .normal_contacts(board)
                    .values()
                    .any(|c| c.is_via() && !c.is_user_fixed())
            {
                current_min_coor = compare;
                current_min_layer = layer;
                found = Some(trace_item.id);
            }
        }

        min_coor = current_min_coor;
        min_layer = current_min_layer;

        match found {
            Some(id) => result.push(id),
            None => return result,
        }
    }
}
