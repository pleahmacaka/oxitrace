// ported from: autoroute/pipeline/DanglingCopper.java

use std::collections::BTreeSet;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::StopConnectionOption;

use crate::net_incompletes::net_incomplete_count;

const MAX_PASSES: i32 = 16;

pub fn remove_dangling_copper(board: &mut BasicBoard) -> bool {
    let nets: BTreeSet<i32> = board
        .items()
        .filter(|i| i.is_routable() && i.net_count() == 1 && i.is_tail(board))
        .map(|i| i.net_numbers[0])
        .collect();

    if nets.is_empty() {
        return false;
    }

    let open_before = open(board, &nets);
    board.generate_snapshot();
    let mut passes = 0;

    while passes < MAX_PASSES && board.remove_trace_tails(-1, StopConnectionOption::None) {
        passes += 1;
    }

    if open(board, &nets) > open_before {
        board.undo(None);

        return false;
    }

    board.pop_snapshot();

    true
}

fn open(board: &BasicBoard, nets: &BTreeSet<i32>) -> i32 {
    nets.iter()
        .map(|&net| net_incomplete_count(board, net, &board.connectable_items(net)))
        .sum()
}
