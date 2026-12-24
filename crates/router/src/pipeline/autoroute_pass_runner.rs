// ported from: autoroute/pipeline/AutoroutePassRunner.java, autoroute/pipeline/LastMileBlockerRipup.java

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet, StopConnectionOption};
use oxitrace_board::state::BoardEvent;
use oxitrace_board::structure::Unit;
use oxitrace_geometry::java::JavaRandom;
use oxitrace_geometry::{FloatPoint, IntBox, TileShape};

use super::autoroute_connection_router::ConnectionAttempt;
use super::batch_autorouter::{BatchAutorouter, is_plane_item};
use super::design_blocks::design_blocked;
use super::ripup_memory::{Outcome, RipupMemory};
use crate::autoroute_attempt_result::AutorouteAttemptState;
use crate::maze::connectable_items;
use crate::net_incompletes::{AirLine, all_airlines, incomplete_counts};

pub const LAST_MILE_MAX_ITEMS: usize = 24;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct FailedConnectionPair {
    net: i32,
    side_a: Vec<i32>,
    side_b: Vec<i32>,
}

impl FailedConnectionPair {
    pub(crate) fn of(
        board: &BasicBoard,
        item: &Arc<Item>,
        net: i32,
    ) -> Option<FailedConnectionPair> {
        if board.rules.nets.get(net)?.contains_plane() {
            return None;
        }

        let connected = item.connected_set(board, net);
        let mut a: Vec<i32> = connected.values().map(|i| i.id).collect();
        let mut b: Vec<i32> = connectable_items(board, net)
            .iter()
            .filter(|i| !connected.contains_key(&i.key()))
            .map(|i| i.id)
            .collect();

        if a.is_empty() || b.is_empty() {
            return None;
        }

        a.sort_unstable();
        b.sort_unstable();
        let (side_a, side_b) = if a[0] <= b[0] { (a, b) } else { (b, a) };

        Some(FailedConnectionPair {
            net,
            side_a,
            side_b,
        })
    }
}

fn padded_net_bounds(board: &BasicBoard, items: &[Arc<Item>]) -> HashMap<i32, IntBox> {
    let mut bounds: HashMap<i32, IntBox> = HashMap::new();

    for item in items {
        let item_box = item.bounding_box(board);

        for &net in &item.net_numbers {
            bounds
                .entry(net)
                .and_modify(|b| *b = b.union(&item_box))
                .or_insert(item_box);
        }
    }

    for b in bounds.values_mut() {
        let pad = 100_000.max(b.width().max(b.height()) / 2);
        *b = b.offset(f64::from(pad));
    }

    bounds
}

pub(crate) struct FailedPairs {
    net_bounds: HashMap<i32, IntBox>,
    regions: HashMap<FailedConnectionPair, Option<IntBox>>,
}

impl FailedPairs {
    pub(crate) fn new(board: &BasicBoard, items: &[Arc<Item>]) -> FailedPairs {
        FailedPairs {
            net_bounds: padded_net_bounds(board, items),
            regions: HashMap::new(),
        }
    }

    pub(crate) fn contains(&self, pair: Option<&FailedConnectionPair>) -> bool {
        pair.is_some_and(|p| self.regions.contains_key(p))
    }

    pub(crate) fn is_reopened(&self, board: &BasicBoard, net: i32, ripped: &[Arc<Item>]) -> bool {
        !ripped.is_empty()
            && self.net_bounds.get(&net).is_none_or(|region| {
                ripped
                    .iter()
                    .any(|i| i.bounding_box(board).intersects(region))
            })
    }

    fn insert(&mut self, pair: FailedConnectionPair) {
        let region = self.net_bounds.get(&pair.net).copied();
        self.regions.insert(pair, region);
    }

    fn invalidate(&mut self, board: &BasicBoard, ripped: &[Arc<Item>]) {
        if self.regions.is_empty() || ripped.is_empty() {
            return;
        }

        let boxes: Vec<IntBox> = ripped.iter().map(|i| i.bounding_box(board)).collect();

        self.regions.retain(|_, region| {
            region.is_some_and(|region| !boxes.iter().any(|b| b.intersects(&region)))
        });
    }
}

fn component_pin_count(board: &BasicBoard, item: &Item) -> usize {
    if item.component_id <= 0 || item.component_id as usize > board.components.count() {
        return 0;
    }

    let component = board.components.get(item.component_id);

    match (component.package(), board.library.packages.as_ref()) {
        (Some(package), Some(packages)) => packages.get(package).pin_count(),
        _ => 0,
    }
}

fn sort_deterministic(board: &BasicBoard, items: &mut [Arc<Item>]) {
    items.sort_by_key(|i| {
        (
            i.net_numbers.first().copied().unwrap_or(0),
            Reverse(component_pin_count(board, i)),
            i.id,
        )
    });
}

fn shuffle(items: &mut [Arc<Item>], random: &mut JavaRandom) {
    for i in (2..=items.len()).rev() {
        let j = random.next_int(i as i32) as usize;
        items.swap(i - 1, j);
    }
}

fn is_routed_first(board: &BasicBoard, item: &Item) -> bool {
    item.net_numbers.iter().any(|&n| {
        board
            .rules
            .nets
            .get(n)
            .is_some_and(|net| net.is_routed_first(&board.rules))
    })
}

fn failed_net_rip_items(board: &BasicBoard, failed_item: &Item, net: i32) -> ItemSet {
    let items = connectable_items(board, net);
    let branched = items.iter().filter(|i| i.is_pin()).count() > 2;
    let offset = board
        .communication
        .physical_to_board(1500.0, Unit::Um)
        .round();
    let region = failed_item.bounding_box(board).offset(offset);

    items
        .into_iter()
        .filter(|i| {
            (i.trace().is_some() || i.is_via())
                && !i.is_user_fixed()
                && i.net_count() == 1
                && (!branched || region.intersects(&i.bounding_box(board)))
        })
        .map(|i| (i.key(), i))
        .collect()
}

pub fn corridor(from: FloatPoint, to: FloatPoint) -> IntBox {
    let (x1, y1) = (from.x.round() as i32, from.y.round() as i32);
    let (x2, y2) = (to.x.round() as i32, to.y.round() as i32);
    let (min_x, max_x) = (x1.min(x2), x1.max(x2));
    let (min_y, max_y) = (y1.min(y2), y1.max(y2));
    let margin = ((max_x - min_x).max(max_y - min_y) / 4).max(1);

    IntBox::new(
        min_x - margin,
        min_y - margin,
        max_x + margin,
        max_y + margin,
    )
}

pub fn is_removable_blocker(
    board: &BasicBoard,
    item: &Item,
    airline_net: i32,
    memory: Option<&RipupMemory>,
) -> bool {
    if !matches!(item.kind, ItemKind::PolylineTrace(_) | ItemKind::Via(_))
        || item.is_deletion_forbidden(board)
        || item.is_user_fixed()
        || item.contains_net(airline_net)
    {
        return false;
    }

    let airline_routed_first = board
        .rules
        .nets
        .get(airline_net)
        .is_some_and(|net| net.is_routed_first(&board.rules));

    if !airline_routed_first && is_routed_first(board, item) {
        return false;
    }

    if let Some(memory) = memory {
        let kept_away_from = memory.nets_not_to_rip(airline_net);

        if item.net_numbers.iter().any(|n| kept_away_from.contains(n)) {
            return false;
        }
    }

    item.net_count() > 0
}

fn corridor_items(board: &BasicBoard, airline: &AirLine) -> ItemSet {
    let corridor = corridor(airline.from_corner, airline.to_corner);

    board.overlapping_objects(&TileShape::from(corridor), -1)
}

pub fn rip_last_mile_blockers(board: &mut BasicBoard, memory: &RipupMemory) -> usize {
    let mut blockers: Vec<Arc<Item>> = Vec::new();

    'airlines: for airline in all_airlines(board) {
        for item in corridor_items(board, &airline).into_values() {
            if blockers.len() >= LAST_MILE_MAX_ITEMS {
                break 'airlines;
            }

            if is_removable_blocker(board, &item, airline.net, Some(memory))
                && !blockers.iter().any(|b| b.id == item.id)
            {
                blockers.push(item);
            }
        }

        if blockers.len() >= LAST_MILE_MAX_ITEMS {
            break;
        }
    }

    for item in &blockers {
        board.remove_item(item.id);
    }

    blockers.len()
}

impl BatchAutorouter {
    pub fn reset_anti_oscillation_state(&mut self) {
        self.pass_state = Default::default();
    }

    pub(crate) fn pass_items(&mut self, board: &BasicBoard, pass_no: i32) -> Vec<Arc<Item>> {
        let mut items = self.autoroute_items(board);
        items.retain(|i| {
            !(self.failure_counts.get(&i.id).is_some_and(|&c| c > 0)
                && design_blocked(board, i, i.net_numbers.first().copied().unwrap_or(0)))
        });

        if items.is_empty() {
            return items;
        }

        if pass_no > 1 {
            self.reorder_single_thread_items(board, &mut items, pass_no);
        } else if self.settings.shuffle_seed != 0 {
            fastrand::Rng::with_seed(self.settings.shuffle_seed).shuffle(&mut items);
        }

        if pass_no == 1 && self.settings.plane_as_priority {
            let (planes, signals): (Vec<_>, Vec<_>) =
                items.drain(..).partition(|i| is_plane_item(board, i));
            items = planes.into_iter().chain(signals).collect();
        }

        priority_items_first(board, &mut items);

        if pass_no == 1
            && let Some(order) = self.ball_escape_order(board)
        {
            order.move_to_front(&mut items);
        }

        items
    }

    fn record_attempt(
        &mut self,
        board: &mut BasicBoard,
        item: &Arc<Item>,
        net: i32,
        state: AutorouteAttemptState,
        ripped: &[Arc<Item>],
        pass_no: i32,
    ) -> Vec<Arc<Item>> {
        if !ripped.is_empty() {
            let ripped_nets: BTreeSet<i32> = ripped
                .iter()
                .flat_map(|i| i.net_numbers.iter().copied())
                .collect();
            self.ripup_memory
                .record_ripup_of_nets(net, &ripped_nets, pass_no);

            if let Some(congestion) = &mut self.connection_router.congestion {
                Arc::make_mut(congestion).record(board, ripped);
            }
        }

        board
            .communication
            .observers
            .notify(|| BoardEvent::Attempt {
                item: item.id,
                net,
                state: state.name().to_string(),
                max_id: board.id_generator.max_generated_id(),
            });

        match state {
            AutorouteAttemptState::Routed
            | AutorouteAttemptState::AlreadyConnected
            | AutorouteAttemptState::NoUnconnectedNets
            | AutorouteAttemptState::ConnectedToPlane => Vec::new(),
            _ => {
                let failure_count = self.failure_counts.entry(item.id).or_insert(0);
                *failure_count += 1;

                if *failure_count < 2 || design_blocked(board, item, net) {
                    return Vec::new();
                }

                let traces_to_rip = failed_net_rip_items(board, item, net);

                if traces_to_rip.is_empty() {
                    return Vec::new();
                }

                board.remove_items(&traces_to_rip);

                traces_to_rip.into_values().collect()
            }
        }
    }

    pub(crate) fn record_result(
        &mut self,
        board: &mut BasicBoard,
        failed_pairs: &mut FailedPairs,
        (item, net, pair): (&Arc<Item>, i32, Option<FailedConnectionPair>),
        (state, ripped): (AutorouteAttemptState, &[Arc<Item>]),
        pass_no: i32,
    ) -> Vec<Arc<Item>> {
        if !ripped.is_empty() {
            failed_pairs.invalidate(board, ripped);
        } else if let Some(pair) = pair
            && state == AutorouteAttemptState::Failed
        {
            failed_pairs.insert(pair);
        }

        let removed = self.record_attempt(board, item, net, state, ripped, pass_no);
        failed_pairs.invalidate(board, &removed);

        removed
    }

    pub(crate) fn finish_pass(
        &mut self,
        board: &mut BasicBoard,
        kept_away_nets_attempted: &BTreeSet<i32>,
        pass_no: i32,
    ) {
        let option = if self.connection_router.remove_unconnected_vias {
            StopConnectionOption::None
        } else {
            StopConnectionOption::FanoutVia
        };
        self.remove_tails(board, option);

        let counts = incomplete_counts(board);
        let mut incomplete_count: i32 = counts.values().sum();
        let current_incomplete_nets: BTreeSet<i32> = counts.into_keys().collect();

        if !self.is_stop_requested()
            && self.resolve_kept_away_outcomes(
                board,
                kept_away_nets_attempted,
                &current_incomplete_nets,
                pass_no,
            )
        {
            incomplete_count = crate::net_incompletes::incomplete_count(board);
        }

        let state = &mut self.pass_state;

        if state.previous_incomplete_count >= 0
            && incomplete_count >= state.previous_incomplete_count
        {
            state.stagnation_count += 1;
        } else {
            state.stagnation_count = 0;
        }

        state.previous_incomplete_count = incomplete_count;
        state.previous_incomplete_nets = current_incomplete_nets;
        self.connection_router.air_line = None;
    }

    pub fn run_single_thread(&mut self, board: &mut BasicBoard, pass_no: i32) -> bool {
        let items = self.pass_items(board, pass_no);

        if items.is_empty() {
            self.connection_router.air_line = None;

            return false;
        }

        let mut failed_pairs = FailedPairs::new(board, &items);
        let mut kept_away_nets_attempted = BTreeSet::new();
        let mut routed = 0;
        let mut not_routed = 0;

        'items: for item in &items {
            self.job.progress(board);
            self.job.candidate(board);

            for &net in &item.net_numbers {
                if self.is_stop_requested() {
                    break 'items;
                }

                board.start_marking_changed_area();
                let pair = FailedConnectionPair::of(board, item, net);
                let mut ripped = ItemSet::new();
                let state = if failed_pairs.contains(pair.as_ref()) {
                    AutorouteAttemptState::Failed
                } else {
                    let nets_not_to_rip = self.nets_not_to_rip_for(net);
                    let mut attempt = ConnectionAttempt {
                        item,
                        net_number: net,
                        ripped_items: &mut ripped,
                        ripup_costs: None,
                        pass_no,
                        nets_not_to_rip: &nets_not_to_rip,
                    };

                    self.connection_router.route(board, &mut attempt).state
                };
                let ripped: Vec<Arc<Item>> = ripped.into_values().collect();

                if self.ripup_memory.is_kept_away(net) {
                    kept_away_nets_attempted.insert(net);
                }

                self.record_result(
                    board,
                    &mut failed_pairs,
                    (item, net, pair),
                    (state, &ripped),
                    pass_no,
                );

                match state {
                    AutorouteAttemptState::Routed => routed += 1,
                    AutorouteAttemptState::AlreadyConnected
                    | AutorouteAttemptState::NoUnconnectedNets
                    | AutorouteAttemptState::ConnectedToPlane => {}
                    _ => not_routed += 1,
                }
            }
        }

        self.finish_pass(board, &kept_away_nets_attempted, pass_no);

        routed > 0 || not_routed > 0
    }

    fn reorder_single_thread_items(
        &self,
        board: &BasicBoard,
        items: &mut Vec<Arc<Item>>,
        pass_no: i32,
    ) {
        let (plane_items, mut signal_items): (Vec<_>, Vec<_>) =
            items.drain(..).partition(|i| is_plane_item(board, i));

        if signal_items.is_empty() {
            *items = plane_items;

            return;
        }

        let state = &self.pass_state;

        let order_seed = self.settings.item_order_seed;

        if state.stagnation_count >= 2 || order_seed.is_some() {
            sort_deterministic(board, &mut signal_items);
            let mut seed =
                i64::from(pass_no) * 1_000_003 + i64::from(board.rules.nets.max_net_number());

            if let Some(order_seed) = order_seed {
                seed = seed.wrapping_mul(31).wrapping_add(order_seed);
            }

            shuffle(&mut signal_items, &mut JavaRandom::new(seed));
        } else if !state.previous_incomplete_nets.is_empty() {
            let (mut persistent, mut other): (Vec<_>, Vec<_>) =
                signal_items.into_iter().partition(|i| {
                    i.net_numbers
                        .iter()
                        .any(|n| state.previous_incomplete_nets.contains(n))
                });
            sort_deterministic(board, &mut persistent);
            sort_deterministic(board, &mut other);
            persistent.extend(other);
            signal_items = persistent;
        } else {
            sort_deterministic(board, &mut signal_items);
        }

        if self.ripup_memory.active_count() > 0 {
            let (kept_away, mut rest): (Vec<_>, Vec<_>) = signal_items.into_iter().partition(|i| {
                i.net_numbers
                    .iter()
                    .any(|&n| self.ripup_memory.is_kept_away(n))
            });
            rest.extend(kept_away);
            signal_items = rest;
        }

        *items = plane_items;
        items.extend(signal_items);
    }

    fn resolve_kept_away_outcomes(
        &mut self,
        board: &mut BasicBoard,
        attempted: &BTreeSet<i32>,
        incomplete_nets: &BTreeSet<i32>,
        pass_no: i32,
    ) -> bool {
        let mut items_removed_by_flip = 0;

        for &net in attempted {
            let routed = !incomplete_nets.contains(&net);

            for kept_from_net in self.ripup_memory.nets_not_to_rip(net) {
                let outcome = self
                    .ripup_memory
                    .record_outcome(net, kept_from_net, routed, pass_no);

                if outcome == Outcome::Flipped {
                    items_removed_by_flip += rip_in_corridors(board, kept_from_net, net);
                }
            }
        }

        items_removed_by_flip > 0
    }
}

fn rip_in_corridors(board: &mut BasicBoard, net: i32, failed_net: i32) -> usize {
    let mut in_the_way = ItemSet::new();

    for airline in all_airlines(board).iter().filter(|a| a.net == failed_net) {
        for item in corridor_items(board, airline).into_values() {
            if item.contains_net(net) && is_removable_blocker(board, &item, failed_net, None) {
                in_the_way.insert(item.key(), item);
            }
        }
    }

    if !in_the_way.is_empty() {
        board.remove_items(&in_the_way);
    }

    in_the_way.len()
}

fn priority_items_first(board: &BasicBoard, items: &mut Vec<Arc<Item>>) {
    let mut plane_items = Vec::new();
    let mut priority_items = Vec::new();
    let mut other_items = Vec::new();

    for item in items.iter() {
        if is_plane_item(board, item) {
            plane_items.push(Arc::clone(item));
        } else if is_routed_first(board, item) {
            priority_items.push(Arc::clone(item));
        } else {
            other_items.push(Arc::clone(item));
        }
    }

    if priority_items.is_empty() {
        return;
    }

    *items = plane_items;
    items.extend(priority_items);
    items.extend(other_items);
}
