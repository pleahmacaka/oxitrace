use std::collections::BTreeSet;
use std::sync::Arc;

use oxitrace_board::command::{Command, CommandError, ItemSnapshot};
use oxitrace_board::drc::all_clearance_violations;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::Item;
use oxitrace_geometry::{IntPoint, Point};
use oxitrace_router::net_incompletes::incomplete_counts;

use crate::load;

const BOARD: &str = "Issue159-setonix_2hp-pcb.dsn";

fn violation_keys(board: &BasicBoard) -> BTreeSet<(i32, i32, i32)> {
    all_clearance_violations(board)
        .iter()
        .map(|v| {
            let (a, b) = (v.first_item.id, v.second_item.id);

            (a.min(b), a.max(b), v.layer)
        })
        .collect()
}

fn unrouted(name: &str) -> oxitrace_scheduler::LoadedBoard {
    let mut loaded = load(name);
    let ids: Vec<i32> = loaded
        .board
        .items()
        .filter(|i| i.trace().is_some() || i.is_via())
        .map(|i| i.id)
        .collect();
    Command::DeleteItems { ids }
        .apply(&mut loaded.board)
        .expect("wiring is deleted");

    loaded
}

fn fingerprint(board: &BasicBoard) -> Vec<String> {
    board
        .items()
        .map(|i| {
            format!(
                "{} {:?} {:?} {}",
                i.id,
                i.bounding_box(board),
                i.net_numbers,
                i.first_layer(board)
            )
        })
        .collect()
}

fn on_layer(board: &BasicBoard, item: &Item, layer: i32) -> bool {
    item.first_layer(board) <= layer && layer <= item.last_layer(board)
}

fn open_count(board: &BasicBoard, net: i32) -> i32 {
    incomplete_counts(board).get(&net).copied().unwrap_or(0)
}

fn distance(a: IntPoint, b: IntPoint) -> i64 {
    let (dx, dy) = (i64::from(a.x - b.x), i64::from(a.y - b.y));

    dx * dx + dy * dy
}

fn pin_pairs(board: &BasicBoard, layer: i32) -> Vec<(i32, IntPoint, IntPoint)> {
    let mut result = Vec::new();

    for net in incomplete_counts(board).into_keys() {
        let centers: Vec<IntPoint> = board
            .connectable_items(net)
            .into_iter()
            .filter(|i| i.is_pin() && on_layer(board, i, layer))
            .filter_map(|p| p.drill_center(board))
            .collect();
        let closest = centers
            .iter()
            .enumerate()
            .flat_map(|(i, a)| centers[i + 1..].iter().map(move |b| (*a, *b)))
            .min_by_key(|(a, b)| distance(*a, *b));

        if let Some((a, b)) = closest {
            result.push((net, a, b));
        }
    }

    result.sort_by_key(|(_, a, b)| distance(*a, *b));

    result
}

fn route(board: &mut BasicBoard, from: IntPoint, to: IntPoint) -> Result<bool, CommandError> {
    let mut start = from;

    for _ in 0..4 {
        let applied = Command::RouteSegment {
            from: start,
            to,
            layer: 0,
        }
        .apply(board)?;
        let progress = applied.route.expect("route progress");

        if progress.completed {
            return Ok(true);
        }

        start = progress.end;
    }

    Ok(false)
}

#[test]
fn manual_route_connects_two_pins_without_violations() {
    let mut loaded = unrouted(BOARD);
    let board = &mut loaded.board;
    let clean = violation_keys(board);
    let nets = pin_pairs(board, 0);

    let routed = nets.iter().find_map(|&(net, a, b)| {
        let snapshot = board.deep_copy();
        let open = open_count(board, net);

        if route(board, a, b) == Ok(true) && open_count(board, net) < open {
            Some(net)
        } else {
            **board = snapshot;

            None
        }
    });

    assert!(routed.is_some(), "some two-pin net routes manually");
    assert!(violation_keys(board).is_subset(&clean));
}

#[test]
fn manual_route_shoves_an_obstacle_trace() {
    let mut loaded = unrouted(BOARD);
    let board = &mut loaded.board;
    let clean = violation_keys(board);
    let nets = pin_pairs(board, 0);

    let shoved = nets.iter().any(|&(net, a, b)| {
        let snapshot = board.deep_copy();
        let other = nets
            .iter()
            .map(|n| n.0)
            .find(|&n| n != net)
            .expect("other net");
        let first_end = Command::RouteSegment {
            from: a,
            to: b,
            layer: 0,
        }
        .apply(board)
        .ok()
        .and_then(|s| s.route)
        .map_or(b, |r| r.end);
        **board = snapshot.deep_copy();
        let middle = IntPoint::new((a.x + first_end.x) / 2, (a.y + first_end.y) / 2);
        let (dx, dy) = (first_end.x - a.x, first_end.y - a.y);
        let half = IntPoint::new(-dy / 8, dx / 8);
        let obstacle = Command::AddTrace {
            net: other,
            points: vec![
                IntPoint::new(middle.x - half.x, middle.y - half.y),
                IntPoint::new(middle.x + half.x, middle.y + half.y),
            ],
            layer: 0,
            width: 0,
        }
        .apply(board);
        let Ok(obstacle) = obstacle else {
            **board = snapshot;

            return false;
        };
        let obstacle_ids: Vec<i32> = obstacle.diff.added.iter().map(|i| i.id).collect();

        if !violation_keys(board).is_subset(&clean) {
            **board = snapshot;

            return false;
        }

        let before = ItemSnapshot::of(board);
        let open = open_count(board, net);
        let ok = route(board, a, b) == Ok(true)
            && open_count(board, net) < open
            && violation_keys(board).is_subset(&clean);
        let moved = obstacle_ids.iter().all(|id| {
            let old = before.items().find(|i| i.id == *id);
            let new = board.item(*id);

            match (old, new) {
                (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
                _ => true,
            }
        });

        if ok && moved {
            true
        } else {
            **board = snapshot;

            false
        }
    });

    assert!(shoved, "a manual route shoves a crossing trace aside");
}

#[test]
fn via_insertion_changes_the_route_layer() {
    let mut loaded = unrouted(BOARD);
    let board = &mut loaded.board;
    let clean = violation_keys(board);
    let nets = pin_pairs(board, 0);
    let last = board.layer_count() - 1;

    let inserted = nets.iter().any(|&(_, a, b)| {
        let snapshot = board.deep_copy();
        let middle = IntPoint::new((a.x + b.x) / 2, (a.y + b.y) / 2);
        let step = Command::RouteSegment {
            from: a,
            to: middle,
            layer: 0,
        }
        .apply(board);
        let Ok(step) = step else {
            **board = snapshot;

            return false;
        };
        let end = step.route.expect("progress").end;
        let via = Command::InsertVia {
            at: end,
            from_layer: 0,
            to_layer: last,
        }
        .apply(board);

        match via {
            Ok(applied)
                if applied.route.map(|r| r.layer) == Some(last)
                    && applied.diff.added.iter().any(|i| i.is_via())
                    && violation_keys(board).is_subset(&clean) =>
            {
                true
            }
            _ => {
                **board = snapshot;

                false
            }
        }
    });

    assert!(inserted, "a via switches the route to the other side");
}

#[test]
fn move_component_rotates_flips_and_undoes_exactly() {
    let mut loaded = unrouted(BOARD);
    let board = &mut loaded.board;
    let clean = violation_keys(board);
    let original = fingerprint(board);

    let mut moved = None;

    for component in 1..=board.components.count() as i32 {
        let Some(Point::Int(at)) = board.components.get(component).location() else {
            continue;
        };
        let command = Command::MoveComponent {
            component,
            to: IntPoint::new(at.x, at.y),
            rotation: 90.0,
            flip: false,
        };

        if command.apply(board).is_ok() {
            moved = Some(component);

            break;
        }
    }

    let component = moved.expect("some component rotates in place");
    assert!(violation_keys(board).is_subset(&clean));
    assert_eq!(
        board.components.get(component).rotation_in_degree() % 90.0,
        0.0
    );

    Command::Undo.apply(board).expect("undo works");
    assert_eq!(fingerprint(board), original);

    let blocked = (1..=board.components.count() as i32).any(|c| {
        let Some(Point::Int(at)) = board.components.get(c).location() else {
            return false;
        };
        let target = (1..=board.components.count() as i32)
            .filter(|&o| o != c)
            .find_map(|o| match board.components.get(o).location() {
                Some(Point::Int(p)) => Some(p),
                _ => None,
            });

        target.is_some_and(|to| {
            let result = Command::MoveComponent {
                component: c,
                to,
                rotation: 0.0,
                flip: true,
            }
            .apply(board);

            result.is_err() && board.components.get(c).location() == Some(Point::Int(at))
        })
    });

    assert!(blocked, "a move onto another component is rejected");
    assert!(violation_keys(board).is_subset(&clean));
}
