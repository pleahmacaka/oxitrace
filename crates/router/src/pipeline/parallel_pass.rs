use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet};
use rustc_hash::FxHashSet;

use super::autoroute_connection_router::{ConnectionAttempt, ConnectionRouter};
use super::autoroute_pass_runner::{FailedConnectionPair, FailedPairs};
use super::batch_autorouter::BatchAutorouter;
use super::memory_pressure::memory_low;
use crate::autoroute_attempt_result::AutorouteAttemptState;

const MAX_RETRIES: u8 = 2;
const IN_FLIGHT_PER_THREAD: usize = 1;

#[derive(Clone)]
struct Work {
    item: Arc<Item>,
    net: i32,
    retries: u8,
    commits_seen: u64,
    pair: Option<FailedConnectionPair>,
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
    joined: FxHashSet<i32>,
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

fn route_on_snapshot(job: Job) -> Outcome {
    let Job {
        snapshot,
        work,
        mut router,
        nets_not_to_rip,
        pass_no,
        ..
    } = job;
    let before: Vec<Arc<Item>> = snapshot.items().cloned().collect();
    let before_ids: FxHashSet<i32> = before.iter().map(|i| i.id).collect();
    let mut board = Arc::try_unwrap(snapshot).unwrap_or_else(|shared| (*shared).clone());
    let item = board
        .item(work.item.id)
        .cloned()
        .unwrap_or_else(|| Arc::clone(&work.item));
    let necked_before = router.necked_route_nets.clone();
    let start_ids = connected_ids(&board, &item, work.net);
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

    for base in &before {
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

    for now in board.items().filter(|i| !before_ids.contains(&i.id)) {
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
    let joined = match board.item(item.id) {
        Some(now) if state == AutorouteAttemptState::Routed => connected_ids(&board, now, work.net)
            .into_iter()
            .filter(|id| before_ids.contains(id) && !start_ids.contains(id))
            .collect(),
        _ => FxHashSet::default(),
    };

    Outcome {
        state,
        ripped: ripped.into_values().collect(),
        removed,
        inserted,
        copyable,
        necked_nets,
        joined,
    }
}

fn connected_ids(board: &BasicBoard, item: &Arc<Item>, net: i32) -> FxHashSet<i32> {
    item.connected_set(board, net)
        .values()
        .map(|i| i.id)
        .collect()
}

fn already_joined(board: &BasicBoard, work: &Work, outcome: &Outcome) -> bool {
    !outcome.joined.is_empty()
        && board.item(work.item.id).is_none_or(|item| {
            item.connected_set(board, work.net)
                .values()
                .any(|i| outcome.joined.contains(&i.id))
        })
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

fn forget_reopened(
    board: &BasicBoard,
    failed_pairs: &FailedPairs,
    in_flight: &mut BTreeMap<u64, Work>,
    ripped: &[Arc<Item>],
) {
    for work in in_flight.values_mut() {
        if failed_pairs.is_reopened(board, work.net, ripped) {
            work.pair = None;
        }
    }
}

impl BatchAutorouter {
    pub(crate) fn run_pass(&mut self, board: &mut BasicBoard, pass_no: i32) -> bool {
        let threads = self.settings.autoroute_max_threads;

        if threads <= 1 {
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

        let mut queue: VecDeque<Work> = items
            .iter()
            .flat_map(|item| {
                item.net_numbers.iter().map(|&net| Work {
                    item: Arc::clone(item),
                    net,
                    retries: 0,
                    commits_seen: 0,
                    pair: None,
                })
            })
            .collect();
        let (job_sender, jobs) = mpsc::channel::<Job>();
        let jobs = Mutex::new(jobs);
        let (result_sender, results) = mpsc::channel::<(u64, Outcome)>();
        let mut failed_pairs = FailedPairs::new(board, &items);
        let mut kept_away_nets_attempted = BTreeSet::new();
        let mut net_commits: BTreeMap<i32, u64> = BTreeMap::new();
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
            let mut in_flight: BTreeMap<u64, Work> = BTreeMap::new();
            let mut next_ticket = 0u64;

            loop {
                let stopping = self.is_stop_requested();

                while !stopping
                    && in_flight.len() < threads * IN_FLIGHT_PER_THREAD
                    && (in_flight.is_empty() || !memory_low())
                {
                    let next = queue
                        .iter()
                        .position(|w| in_flight.values().all(|f| f.net != w.net))
                        .unwrap_or_default();
                    let Some(mut work) = queue.remove(next) else {
                        break;
                    };
                    work.commits_seen = net_commits.get(&work.net).copied().unwrap_or(0);
                    work.pair = FailedConnectionPair::of(board, &work.item, work.net);

                    if failed_pairs.contains(work.pair.as_ref()) {
                        let removed = self.record_result(
                            board,
                            &mut failed_pairs,
                            (&work.item, work.net, None),
                            (AutorouteAttemptState::Failed, &[]),
                            pass_no,
                        );
                        stale |= !removed.is_empty();
                        forget_reopened(board, &failed_pairs, &mut in_flight, &removed);
                        not_routed += 1;

                        continue;
                    }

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

                    in_flight.insert(next_ticket, work);
                    next_ticket += 1;
                }

                if in_flight.is_empty() {
                    break;
                }

                let Ok(first) = results.recv() else {
                    break;
                };
                let ready: Vec<_> = std::iter::once(first).chain(results.try_iter()).collect();

                for (ticket, outcome) in ready {
                    let Some(work) = in_flight.remove(&ticket) else {
                        continue;
                    };

                    if stopping {
                        continue;
                    }
                    let raced =
                        net_commits.get(&work.net).copied().unwrap_or(0) != work.commits_seen;
                    let fresh = !raced || !already_joined(board, &work, &outcome);
                    let (state, ripped) = if fresh && outcome.copyable && apply(board, &outcome) {
                        self.job.progress(board);
                        self.job.candidate(board);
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
                    *net_commits.entry(work.net).or_default() += 1;

                    if self.ripup_memory.is_kept_away(work.net) {
                        kept_away_nets_attempted.insert(work.net);
                    }

                    let removed = self.record_result(
                        board,
                        &mut failed_pairs,
                        (&work.item, work.net, work.pair),
                        (state, &ripped),
                        pass_no,
                    );
                    forget_reopened(board, &failed_pairs, &mut in_flight, &ripped);
                    forget_reopened(board, &failed_pairs, &mut in_flight, &removed);

                    match state {
                        AutorouteAttemptState::Routed => routed += 1,
                        AutorouteAttemptState::AlreadyConnected
                        | AutorouteAttemptState::NoUnconnectedNets
                        | AutorouteAttemptState::ConnectedToPlane => {}
                        _ => not_routed += 1,
                    }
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
