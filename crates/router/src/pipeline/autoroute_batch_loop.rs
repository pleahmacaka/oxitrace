// ported from: autoroute/pipeline/AutorouteBatchLoop.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::StopConnectionOption;

use super::autoroute_pass_runner::rip_last_mile_blockers;
use super::batch_autorouter::{
    BatchAutorouter, BoardHistory, FANOUT_RECOVERY_STAGNATION_PASSES, LAST_MILE_INCOMPLETE_LIMIT,
    LAST_MILE_MAX_ATTEMPTS, LAST_MILE_STAGNATION_PASSES, MAX_HISTORY_SIZE,
    MAXIMUM_TRIES_ON_THE_SAME_BOARD, RoutePhase, STAGNATION_SCORE_THRESHOLD, STOP_AT_PASS_MINIMUM,
    STOP_AT_PASS_MODULO, StopReason, board_hash, board_score,
};
use super::batch_fanout::{fanout_board, smd_pins};

const IMPROVED_STAGNATION_PASS_LIMIT: i32 = 4;

impl BatchAutorouter {
    pub fn run_batch_loop(&mut self, board: &mut BasicBoard) -> bool {
        let any_routable = (0..self.settings.layer_count())
            .any(|i| self.settings.layer_active(i) && board.layer_structure.layers[i].is_signal);

        if !any_routable {
            self.stop_for(StopReason::Cancelled);

            return false;
        }

        self.reset_anti_oscillation_state();
        self.last_stop_reason = None;
        self.failure_counts.clear();
        let mut history = BoardHistory::default();

        if self.settings.fanout_enabled && !smd_pins(board).is_empty() {
            self.fanout_timed_out = fanout_board(self, board).timed_out;
        }

        let router_enabled = self.is_router_enabled();
        let mut continue_autorouting = router_enabled;

        if router_enabled {
            let hash = board_hash(board);
            self.pass_loop_start_hash = Some(hash);

            if self
                .repeated_pass_loop_starts
                .as_ref()
                .is_some_and(|starts| starts.contains(&hash))
            {
                self.last_stop_reason = Some(StopReason::Repeated);
                continue_autorouting = false;
            }
        }

        let mut current_pass = 1;
        let mut consecutive_no_improvement_passes = 0;
        let mut fanout_recovery_applied = false;
        let mut last_mile_attempts = 0;
        let mut last_best_score = f32::NEG_INFINITY;
        let mut global_best_score = f32::NEG_INFINITY;
        let mut pass_of_best_score = 0;

        while continue_autorouting && !self.is_stop_requested() {
            self.job
                .checkpoint(board, RoutePhase::Autoroute, current_pass);

            if self.job.is_cancelled() {
                self.stop_for(StopReason::Cancelled);
                break;
            }

            if self.settings.max_passes > 0 && current_pass > self.settings.max_passes {
                self.stop_for(StopReason::MaxPasses);
                break;
            }

            history.add(board);
            board.split_search_trees_by_layer();
            continue_autorouting = self.run_pass(board, current_pass);
            self.passes = current_pass;
            let (mut score_after, mut incomplete_after) = board_score(board);
            let stop_requested = self.is_stop_requested();
            let may_stop = current_pass >= self.settings.min_passes;
            let stagnation_pass_limit = if self.settings.deterministic || self.job.races_alone() {
                self.settings.stagnation_pass_limit
            } else {
                self.settings
                    .stagnation_pass_limit
                    .min(IMPROVED_STAGNATION_PASS_LIMIT)
            };

            if (history.size() >= STOP_AT_PASS_MINIMUM || stop_requested)
                && ((current_pass % STOP_AT_PASS_MODULO == 0
                    && current_pass >= STOP_AT_PASS_MINIMUM as i32)
                    || stop_requested)
                && history.max_score() > score_after
            {
                let Some((restored, rank)) = history.restore_board(MAXIMUM_TRIES_ON_THE_SAME_BOARD)
                else {
                    if may_stop {
                        self.stop_for(StopReason::NoImprovement);
                        break;
                    }

                    current_pass += 1;
                    continue;
                };

                if may_stop && stagnation_pass_limit > 0 && rank > MAX_HISTORY_SIZE {
                    self.stop_for(StopReason::Stagnation);
                    break;
                }

                *board = restored;
                self.failure_counts.clear();
                self.reset_anti_oscillation_state();
                consecutive_no_improvement_passes = 0;
                (score_after, incomplete_after) = board_score(board);
                last_best_score = score_after;
            }

            if current_pass >= STOP_AT_PASS_MINIMUM as i32 && continue_autorouting {
                if score_after > last_best_score + STAGNATION_SCORE_THRESHOLD {
                    consecutive_no_improvement_passes = 0;
                    last_best_score = score_after;
                } else {
                    consecutive_no_improvement_passes += 1;

                    if self.settings.fanout_enabled
                        && !fanout_recovery_applied
                        && incomplete_after > 0
                        && consecutive_no_improvement_passes >= FANOUT_RECOVERY_STAGNATION_PASSES
                    {
                        self.remove_tails(board, StopConnectionOption::None);
                        (score_after, incomplete_after) = board_score(board);
                        last_best_score = score_after;
                        consecutive_no_improvement_passes = 0;
                        pass_of_best_score = current_pass;
                        fanout_recovery_applied = true;
                    }

                    if incomplete_after > 0
                        && incomplete_after <= LAST_MILE_INCOMPLETE_LIMIT
                        && last_mile_attempts < LAST_MILE_MAX_ATTEMPTS
                        && consecutive_no_improvement_passes >= LAST_MILE_STAGNATION_PASSES
                    {
                        let removed = rip_last_mile_blockers(board, &self.ripup_memory);
                        last_mile_attempts += 1;

                        if removed > 0 {
                            (score_after, _) = board_score(board);
                            last_best_score = score_after;
                            consecutive_no_improvement_passes = 0;
                        }
                    }

                    if may_stop
                        && stagnation_pass_limit > 0
                        && consecutive_no_improvement_passes >= stagnation_pass_limit
                    {
                        self.stop_for(StopReason::Stagnation);
                        break;
                    }
                }

                if score_after > global_best_score + STAGNATION_SCORE_THRESHOLD {
                    global_best_score = score_after;
                    pass_of_best_score = current_pass;
                } else if may_stop
                    && stagnation_pass_limit > 0
                    && current_pass - pass_of_best_score >= stagnation_pass_limit
                {
                    self.stop_for(StopReason::Stagnation);
                    break;
                }
            } else if incomplete_after == 0 && score_after > STAGNATION_SCORE_THRESHOLD {
                consecutive_no_improvement_passes = 0;
                last_best_score = score_after;
            }

            if continue_autorouting && !self.is_stop_requested() {
                current_pass += 1;
            }
        }

        let (current_final_score, _) = board_score(board);

        if history.max_score() > current_final_score
            && let Some((best, _)) = history.restore_board(0)
        {
            *board = best;
        }

        let stop_requested = self.is_stop_requested();

        if self.last_stop_reason.is_none() {
            self.last_stop_reason = Some(if self.job.is_cancelled() {
                StopReason::Cancelled
            } else if self.job.is_timed_out() {
                StopReason::TimedOut
            } else if stop_requested {
                StopReason::Stagnation
            } else {
                StopReason::Completed
            });
        }

        if router_enabled && !stop_requested && self.last_stop_reason != Some(StopReason::Repeated)
        {
            self.remove_tails(board, StopConnectionOption::None);
        }

        !stop_requested
    }
}
