use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;

use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet};
use oxitrace_geometry::IntBox;

use super::autoroute_connection_router::{ConnectionAttempt, ConnectionRouter, unconnected_set};
use super::batch_autorouter::BatchAutorouter;
use crate::autoroute_attempt_result::AutorouteAttemptState;

const FOOTPRINT_MARGIN_UM: f64 = 1_500.0;
const MAX_RETRIES: u8 = 2;
const IN_FLIGHT_PER_THREAD: usize = 2;
const LOOKAHEAD_PER_THREAD: usize = 8;

#[derive(Clone)]
struct Work {
    item: Arc<Item>,
    net: i32,
    retries: u8,
}

struct Job {
    ticket: u64,
    snapshot: Arc<BasicBoard>,
    work: Work,
    router: ConnectionRouter,
    nets_not_to_rip: Vec<i32>,
    pass_no: i32,
}

struct Outcome {
    state: AutorouteAttemptState,
    ripped: Vec<Arc<Item>>,
    removed: Vec<Arc<Item>>,
    inserted: Vec<(Item, bool, usize)>,
    copyable: bool,
    necked_nets: Vec<i32>,
}

fn is_copyable(item: &Item) -> bool {
    matches!(item.kind, ItemKind::PolylineTrace(_) | ItemKind::Via(_))
}

fn same_content(a: &Item, b: &Item) -> bool {
    if a.net_numbers != b.net_numbers
        || a.clearance_class != b.clearance_class
        || a.fixed_state != b.fixed_state
    {
        return false;
    }

    match (&a.kind, &b.kind) {
        (ItemKind::Via(x), ItemKind::Via(y)) => {
            x.padstack_id == y.padstack_id
                && x.center == y.center
                && x.attach_allowed == y.attach_allowed
        }
        (ItemKind::PolylineTrace(x), ItemKind::PolylineTrace(y)) => {
            x.layer == y.layer
                && x.half_width == y.half_width
                && x.polyline.lines.len() == y.polyline.lines.len()
                && x.polyline
                    .lines
                    .iter()
                    .zip(&y.polyline.lines)
                    .all(|(l, m)| l.a == m.a && l.b == m.b)
        }
        _ => false,
    }
}

fn footprint(board: &BasicBoard, item: &Arc<Item>, net: i32, margin: f64) -> Option<IntBox> {
    let unconnected = unconnected_set(board, item, net);

    if unconnected.is_empty() {
        return None;
    }

    let own = item.bounding_box(board);
    let centre = |b: &IntBox| {
        (
            (f64::from(b.ll.x) + f64::from(b.ur.x)) / 2.0,
            (f64::from(b.ll.y) + f64::from(b.ur.y)) / 2.0,
        )
    };
    let (cx, cy) = centre(&own);
    let nearest = unconnected
        .values()
        .filter(|i| !matches!(i.kind, ItemKind::ConductionArea(_)))
        .map(|i| i.bounding_box(board))
        .min_by(|a, b| {
            let distance = |r: &IntBox| {
                let (x, y) = centre(r);

                (x - cx).powi(2) + (y - cy).powi(2)
            };

            distance(a).total_cmp(&distance(b))
        });

    let area = nearest.map_or(own, |n| own.union(&n));

    Some(area.offset(margin))
}

fn route_on_snapshot(job: Job) -> Outcome {
    let Job {
        snapshot,
        work,
        mut router,
        nets_not_to_rip,
        pass_no,
        ..
    } = job;
    let mut board = (*snapshot).clone();
    let item = board
        .item(work.item.id)
        .cloned()
        .unwrap_or_else(|| Arc::clone(&work.item));
    let necked_before = router.necked_route_nets.clone();
    board.start_marking_changed_area();
    let mut ripped = ItemSet::new();
    let mut attempt = ConnectionAttempt {
        item: &item,
        net_number: work.net,
        ripped_items: &mut ripped,
        ripup_costs: None,
        pass_no,
        nets_not_to_rip: &nets_not_to_rip,
    };
    let state = router.route(&mut board, &mut attempt).state;
    router.database.finish_autoroute(&mut board);

    let mut removed = Vec::new();
    let mut inserted = Vec::new();
    let mut copyable = true;

    for base in snapshot.items() {
        match board.item(base.id) {
            Some(now) if Arc::ptr_eq(now, base) => {}
            Some(now) => {
                copyable &= is_copyable(base) && is_copyable(now);
                removed.push(Arc::clone(base));
                inserted.push((
                    (**now).clone(),
                    true,
                    now.clearance_violations(&board).len(),
                ));
            }
            None => {
                copyable &= is_copyable(base);
                removed.push(Arc::clone(base));
            }
        }
    }

    for now in board.items().filter(|i| !snapshot.is_on_board(i.id)) {
        copyable &= is_copyable(now);
        inserted.push((
            (**now).clone(),
            false,
            now.clearance_violations(&board).len(),
        ));
    }

    let necked_nets = router
        .necked_route_nets
        .difference(&necked_before)
        .copied()
        .collect();

    Outcome {
        state,
        ripped: ripped.into_values().collect(),
        removed,
        inserted,
        copyable,
        necked_nets,
    }
}

fn apply(board: &mut BasicBoard, outcome: &Outcome) -> bool {
    let unchanged = outcome
        .removed
        .iter()
        .all(|base| match board.item(base.id) {
            Some(now) => Arc::ptr_eq(now, base) || same_content(now, base),
            None => false,
        });

    if !unchanged {
        return false;
    }

    let restore: Vec<Item> = outcome
        .removed
        .iter()
        .filter_map(|base| board.item(base.id).map(|now| (**now).clone()))
        .collect();

    for base in &outcome.removed {
        board.remove_item(base.id);
    }

    let mut placed = Vec::with_capacity(outcome.inserted.len());

    for (item, keep_id, violations) in &outcome.inserted {
        let mut item = item.clone();

        if !keep_id {
            item.id = board.id_generator.new_id();
        }

        placed.push((board.insert_item(item), *violations));
    }

    let clean = placed
        .iter()
        .all(|(item, violations)| item.clearance_violations(board).len() <= *violations);

    if clean {
        return true;
    }

    for (item, _) in &placed {
        board.remove_item(item.id);
    }

    for item in restore {
        board.insert_item(item);
    }

    false
}

impl BatchAutorouter {
    pub(crate) fn run_pass(&mut self, board: &mut BasicBoard, pass_no: i32) -> bool {
        let threads = self.settings.autoroute_max_threads;

        if threads <= 1 || pass_no > 1 {
            return self.run_single_thread(board, pass_no);
        }

        self.run_parallel(board, pass_no, threads)
    }

    fn run_parallel(&mut self, board: &mut BasicBoard, pass_no: i32, threads: usize) -> bool {
        let items = self.pass_items(board, pass_no);

        if items.is_empty() {
            self.connection_router.air_line = None;

            return false;
        }

        let margin = FOOTPRINT_MARGIN_UM / board_unit_to_um(board);
        let mut queue: VecDeque<Work> = items
            .iter()
            .flat_map(|item| {
                item.net_numbers.iter().map(|&net| Work {
                    item: Arc::clone(item),
                    net,
                    retries: 0,
                })
            })
            .collect();
        let (job_sender, jobs) = mpsc::channel::<Job>();
        let jobs = Mutex::new(jobs);
        let (result_sender, results) = mpsc::channel::<(u64, Outcome)>();
        let mut kept_away_nets_attempted = BTreeSet::new();
        let mut routed = 0;
        let mut not_routed = 0;

        thread::scope(|scope| {
            for _ in 0..threads {
                let jobs = &jobs;
                let result_sender = result_sender.clone();

                scope.spawn(move || {
                    loop {
                        let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        let Ok(job) = job else {
                            break;
                        };
                        let ticket = job.ticket;

                        if result_sender
                            .send((ticket, route_on_snapshot(job)))
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            }

            drop(result_sender);

            let mut snapshot = Arc::new(board.clone());
            let mut stale = false;
            let mut in_flight: BTreeMap<u64, (Work, Option<IntBox>)> = BTreeMap::new();
            let mut ready: HashMap<u64, Outcome> = HashMap::new();
            let mut footprints: HashMap<(i32, i32), Option<IntBox>> = HashMap::new();
            let mut footprint_version = board.item_list.content_version();
            let mut next_ticket = 0u64;

            loop {
                let stopping = self.is_stop_requested();

                if board.item_list.content_version() != footprint_version {
                    footprints.clear();
                    footprint_version = board.item_list.content_version();
                }

                while !stopping && in_flight.len() < threads * IN_FLIGHT_PER_THREAD {
                    let lookahead = queue.len().min(threads * LOOKAHEAD_PER_THREAD);
                    let busy_nets: BTreeSet<i32> = in_flight.values().map(|(w, _)| w.net).collect();
                    let busy_areas: Vec<IntBox> =
                        in_flight.values().filter_map(|(_, area)| *area).collect();
                    let pick = (0..lookahead).find_map(|i| {
                        let work = &queue[i];

                        if busy_nets.contains(&work.net) {
                            return None;
                        }

                        let area = *footprints
                            .entry((work.item.id, work.net))
                            .or_insert_with(|| footprint(board, &work.item, work.net, margin));
                        let free =
                            area.is_none_or(|a| !busy_areas.iter().any(|b| b.intersects(&a)));

                        free.then_some((i, area))
                    });
                    let Some((index, area)) = pick else {
                        break;
                    };
                    let Some(work) = queue.remove(index) else {
                        break;
                    };

                    if stale {
                        snapshot = Arc::new(board.clone());
                        stale = false;
                    }

                    let job = Job {
                        ticket: next_ticket,
                        snapshot: Arc::clone(&snapshot),
                        work: work.clone(),
                        router: self.connection_router.for_worker(),
                        nets_not_to_rip: self.nets_not_to_rip_for(work.net),
                        pass_no,
                    };

                    if job_sender.send(job).is_err() {
                        break;
                    }

                    in_flight.insert(next_ticket, (work, area));
                    next_ticket += 1;
                }

                let Some(&oldest) = in_flight.keys().next() else {
                    break;
                };
                while !ready.contains_key(&oldest) {
                    let Ok((ticket, outcome)) = results.recv() else {
                        break;
                    };
                    ready.insert(ticket, outcome);
                }
                let (Some(outcome), Some((work, _))) =
                    (ready.remove(&oldest), in_flight.remove(&oldest))
                else {
                    break;
                };

                if stopping {
                    continue;
                }
                let (state, ripped) = if outcome.copyable && apply(board, &outcome) {
                    self.connection_router
                        .necked_route_nets
                        .extend(&outcome.necked_nets);

                    (outcome.state, outcome.ripped)
                } else if work.retries < MAX_RETRIES {
                    queue.push_front(Work {
                        retries: work.retries + 1,
                        ..work
                    });

                    continue;
                } else {
                    self.route_live(board, &work, pass_no)
                };

                stale = true;

                if self.ripup_memory.is_kept_away(work.net) {
                    kept_away_nets_attempted.insert(work.net);
                }

                self.record_attempt(board, &work.item, work.net, state, &ripped, pass_no);

                match state {
                    AutorouteAttemptState::Routed => routed += 1,
                    AutorouteAttemptState::AlreadyConnected
                    | AutorouteAttemptState::NoUnconnectedNets
                    | AutorouteAttemptState::ConnectedToPlane => {}
                    _ => not_routed += 1,
                }
            }
            drop(job_sender);
        });

        self.finish_pass(board, &kept_away_nets_attempted, pass_no);

        routed > 0 || not_routed > 0
    }

    fn route_live(
        &mut self,
        board: &mut BasicBoard,
        work: &Work,
        pass_no: i32,
    ) -> (AutorouteAttemptState, Vec<Arc<Item>>) {
        board.start_marking_changed_area();
        let nets_not_to_rip = self.nets_not_to_rip_for(work.net);
        let mut ripped = ItemSet::new();
        let mut attempt = ConnectionAttempt {
            item: &work.item,
            net_number: work.net,
            ripped_items: &mut ripped,
            ripup_costs: None,
            pass_no,
            nets_not_to_rip: &nets_not_to_rip,
        };
        let state = self.connection_router.route(board, &mut attempt).state;

        (state, ripped.into_values().collect())
    }
}
