use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::mpsc;

use oxitrace_board::command::{BoardDiff, Command, ItemSnapshot};
use oxitrace_board::drc::{all_clearance_violations, board_unit_to_um};
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::{IntPoint, Point};
use oxitrace_protocol::{
    AttemptSummary, BoardMetrics, BoardSummary, ComponentSummary, DiffCounts, EditCommand,
    ExportFormat, ItemSummary, NetLength, Response, RouteOptions, RouteStep, SessionId,
    SessionInfo, SessionOp, UnroutedSummary, ViolationSummary,
};
use oxitrace_router::autoroute_attempt_result::{AutorouteAttemptResult, AutorouteAttemptState};
use oxitrace_router::net_incompletes::{
    AirLine, all_airlines, incomplete_count, incomplete_counts, maximum_connections,
};
use oxitrace_router::pipeline::design_blocks::blocked_airline_count;
use oxitrace_router::pipeline::{ConnectionAttempt, ConnectionRouter, route_board_with};

use crate::render::render_png;
use crate::routing::{LoadedBoard, apply_route_options};
use crate::views::{board_view, diff_view};
use crate::{JobHandle, JobOutput, Scheduler};

const UNDO_DEPTH: usize = 32;
const DEFAULT_LIMIT: usize = 50;

type Op = Box<dyn FnOnce(&mut Session) + Send>;

pub struct Session {
    loaded: LoadedBoard,
    undo: Vec<BasicBoard>,
    redo: Vec<BasicBoard>,
    name: String,
}

#[derive(Clone)]
pub struct SessionHandle {
    pub id: SessionId,
    pub name: String,
    ops: mpsc::Sender<Op>,
}

impl SessionHandle {
    pub fn call<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Session) -> T + Send + 'static,
    ) -> Result<T, String> {
        let (reply, answer) = mpsc::channel();
        self.ops
            .send(Box::new(move |s| {
                let _ = reply.send(op(s));
            }))
            .map_err(|_| format!("session {} is closed", self.id))?;

        answer
            .recv()
            .map_err(|_| format!("session {} stopped", self.id))
    }
}

#[derive(Default)]
pub struct Sessions {
    inner: Mutex<(SessionId, BTreeMap<SessionId, SessionHandle>)>,
}

impl Sessions {
    pub fn load(
        &self,
        file_name: String,
        dsn: Vec<u8>,
        options: RouteOptions,
    ) -> Result<(SessionHandle, BoardSummary), String> {
        let (ops, received) = mpsc::channel::<Op>();
        let (loaded_tx, loaded_rx) = mpsc::channel();
        let name = file_name.clone();

        std::thread::spawn(move || {
            let mut session = match LoadedBoard::load(&dsn, &file_name, &options) {
                Ok(loaded) => Session {
                    loaded,
                    undo: Vec::new(),
                    redo: Vec::new(),
                    name: file_name,
                },
                Err(e) => {
                    let _ = loaded_tx.send(Err(e));

                    return;
                }
            };
            let _ = loaded_tx.send(Ok(session.summary()));

            for op in received {
                op(&mut session);
            }
        });

        let summary = loaded_rx
            .recv()
            .map_err(|_| "session thread stopped while loading".to_string())??;
        let mut inner = self.lock();
        inner.0 += 1;
        let handle = SessionHandle {
            id: inner.0,
            name,
            ops,
        };
        inner.1.insert(handle.id, handle.clone());

        Ok((handle, summary))
    }

    pub fn get(&self, id: SessionId) -> Option<SessionHandle> {
        self.lock().1.get(&id).cloned()
    }

    pub fn list(&self) -> Vec<SessionInfo> {
        self.lock()
            .1
            .values()
            .map(|h| SessionInfo {
                id: h.id,
                name: h.name.clone(),
            })
            .collect()
    }

    pub fn close(&self, id: SessionId) -> bool {
        self.lock().1.remove(&id).is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (SessionId, BTreeMap<SessionId, SessionHandle>)> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub fn session_request(
    scheduler: &Scheduler,
    sessions: &Sessions,
    session: SessionId,
    op: SessionOp,
) -> Response {
    let Some(handle) = sessions.get(session) else {
        return error(format!("unknown session {session}"));
    };

    let outcome = match op {
        SessionOp::Close => {
            sessions.close(session);

            Ok(Response::Ok)
        }
        SessionOp::Autoroute { options } => {
            let target = handle.clone();
            let task = Box::new(move |job: &JobHandle| {
                let job = job.clone();

                target.call(move |s| s.autoroute(&job, &options))?
            });

            Ok(Response::Submitted {
                job: scheduler.submit_task(handle.name.clone(), task),
            })
        }
        op => handle.call(move |s| s.respond(op)).and_then(|r| r),
    };

    outcome.unwrap_or_else(error)
}

fn error(message: String) -> Response {
    Response::Error { message }
}

impl Session {
    fn board(&self) -> &BasicBoard {
        &self.loaded.board
    }

    fn respond(&mut self, op: SessionOp) -> Result<Response, String> {
        Ok(match op {
            SessionOp::Summary => Response::Summary {
                summary: self.summary(),
            },
            SessionOp::Query { net, area, limit } => self.query(net.as_deref(), area, limit)?,
            SessionOp::Components { limit } => self.components(limit),
            SessionOp::Edit { command } => self.edit(command)?,
            SessionOp::RouteConnection { item, net } => self.route_connection(item, net)?,
            SessionOp::RouteNet { net } => self.route_net(&net)?,
            SessionOp::Drc { limit } => self.drc(limit),
            SessionOp::Metrics => Response::Metrics {
                metrics: self.metrics(),
            },
            SessionOp::Unrouted { limit, diagnose } => self.unrouted(limit, diagnose),
            SessionOp::NetLengths { net, limit } => self.net_lengths(net.as_deref(), limit)?,
            SessionOp::Export { format } => self.export(format)?,
            SessionOp::Render { width, height } => Response::File {
                name: "preview.png".to_string(),
                bytes: render_png(self.board(), width, height)?,
            },
            SessionOp::View => Response::Board {
                board: board_view(self.board(), &ItemSnapshot::of(self.board())),
            },
            SessionOp::Autoroute { .. } | SessionOp::Close => {
                return Err("unexpected session operation".to_string());
            }
        })
    }

    pub fn summary(&self) -> BoardSummary {
        let board = self.board();
        let bounds = board
            .outline()
            .map(|o| o.bounding_box(board))
            .map_or([0; 4], |b| [b.ll.x, b.ll.y, b.ur.x, b.ur.y]);

        BoardSummary {
            name: self.name.clone(),
            layers: board
                .layer_structure
                .layers
                .iter()
                .map(|l| l.name.clone())
                .collect(),
            nets: board.rules.nets.max_net_number().max(0) as usize,
            components: board.components.count(),
            items: board.items().count(),
            bounds,
            um_per_unit: board_unit_to_um(board),
            metrics: self.metrics(),
        }
    }

    pub fn metrics(&self) -> BoardMetrics {
        let board = self.board();
        let connections = maximum_connections(board);
        let unrouted = incomplete_count(board);
        let mut vias = 0;
        let mut traces = 0;
        let mut length = 0.0;

        for item in board.items() {
            match &item.kind {
                ItemKind::Via(_) => vias += 1,
                ItemKind::PolylineTrace(trace) => {
                    traces += 1;
                    length += trace.polyline.length_approx();
                }
                _ => {}
            }
        }

        BoardMetrics {
            connections,
            unrouted,
            completion: if connections > 0 {
                f64::from(connections - unrouted) / f64::from(connections)
            } else {
                1.0
            },
            vias,
            traces,
            trace_length_mm: length * board_unit_to_um(board) / 1000.0,
        }
    }

    fn net_numbers(&self, name: &str) -> Result<Vec<i32>, String> {
        let numbers: Vec<i32> = self
            .board()
            .rules
            .nets
            .get_by_name(name)
            .iter()
            .map(|n| n.net_number)
            .collect();

        if numbers.is_empty() {
            return Err(format!("unknown net '{name}'"));
        }

        Ok(numbers)
    }

    fn item_summary(&self, item: &Item) -> ItemSummary {
        let board = self.board();
        let b = item.bounding_box(board);
        let component = (item.component_id > 0
            && (item.component_id as usize) <= board.components.count())
        .then(|| board.components.get(item.component_id).name.clone());

        ItemSummary {
            id: item.id,
            kind: item.class_name().to_string(),
            nets: item
                .net_numbers
                .iter()
                .filter_map(|n| board.rules.nets.get(*n).map(|n| n.name.clone()))
                .collect(),
            layers: [item.first_layer(board), item.last_layer(board)],
            bounds: [b.ll.x, b.ll.y, b.ur.x, b.ur.y],
            fixed: item.fixed_state != FixedState::Unfixed,
            component,
        }
    }

    fn query(
        &self,
        net: Option<&str>,
        area: Option<[i32; 4]>,
        limit: Option<usize>,
    ) -> Result<Response, String> {
        let board = self.board();
        let nets = net.map(|n| self.net_numbers(n)).transpose()?;
        let matches: Vec<&std::sync::Arc<Item>> = board
            .items()
            .filter(|i| {
                nets.as_ref()
                    .is_none_or(|nets| nets.iter().any(|n| i.contains_net(*n)))
            })
            .filter(|i| {
                area.is_none_or(|[x0, y0, x1, y1]| {
                    let b = i.bounding_box(board);

                    b.ll.x <= x1 && b.ur.x >= x0 && b.ll.y <= y1 && b.ur.y >= y0
                })
            })
            .collect();

        Ok(Response::Items {
            total: matches.len(),
            items: matches
                .iter()
                .take(limit.unwrap_or(DEFAULT_LIMIT))
                .map(|i| self.item_summary(i))
                .collect(),
        })
    }

    fn components(&self, limit: Option<usize>) -> Response {
        let all = self.board().components.all();

        Response::Components {
            total: all.len(),
            components: all
                .iter()
                .take(limit.unwrap_or(DEFAULT_LIMIT))
                .map(|c| ComponentSummary {
                    name: c.name.clone(),
                    location: c.location().map(|p| int_pair(&p)),
                    rotation: c.rotation_in_degree(),
                    front: c.placed_on_front(),
                    fixed: c.position_fixed,
                })
                .collect(),
        }
    }

    fn checkpoint(&mut self) {
        self.undo.push(self.loaded.board.deep_copy());

        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }

        self.redo.clear();
    }

    fn changed_since(&self, before: &ItemSnapshot) -> DiffCounts {
        counts(&BoardDiff::between(before, &ItemSnapshot::of(self.board())))
    }

    fn edit(&mut self, command: EditCommand) -> Result<Response, String> {
        let before = ItemSnapshot::of(self.board());
        let mut route = None;

        match command {
            EditCommand::Undo => self.swap_history(true)?,
            EditCommand::Redo => self.swap_history(false)?,
            command => {
                let command = self.board_command(command)?;
                self.checkpoint();

                match command.apply(&mut self.loaded.board) {
                    Ok(applied) => {
                        route = applied.route.map(|r| RouteStep {
                            end: [r.end.x, r.end.y],
                            layer: r.layer,
                            completed: r.completed,
                        });
                    }
                    Err(e) => {
                        if let Some(previous) = self.undo.pop() {
                            *self.loaded.board = previous;
                        }

                        return Err(e.to_string());
                    }
                }
            }
        }

        let diff = BoardDiff::between(&before, &ItemSnapshot::of(self.board()));

        Ok(Response::Edited {
            diff: counts(&diff),
            unrouted: incomplete_count(self.board()),
            changes: diff_view(self.board(), &diff),
            route,
        })
    }

    fn swap_history(&mut self, undo: bool) -> Result<(), String> {
        let (from, to) = if undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(board) = from.pop() else {
            return Err(if undo {
                "nothing to undo".to_string()
            } else {
                "nothing to redo".to_string()
            });
        };
        to.push(std::mem::replace(&mut *self.loaded.board, board));

        Ok(())
    }

    fn board_command(&self, command: EditCommand) -> Result<Command, String> {
        Ok(match command {
            EditCommand::AddTrace {
                net,
                points,
                layer,
                width,
            } => Command::AddTrace {
                net: self.net_numbers(&net)?[0],
                points: points.iter().map(|[x, y]| IntPoint::new(*x, *y)).collect(),
                layer,
                width: width.unwrap_or(0),
            },
            EditCommand::DeleteItems { ids } => Command::DeleteItems { ids },
            EditCommand::RipupNet { net } => {
                let nets = self.net_numbers(&net)?;
                let ids = self
                    .board()
                    .items()
                    .filter(|i| i.is_routable() && nets.iter().any(|n| i.contains_net(*n)))
                    .map(|i| i.id)
                    .collect();

                Command::DeleteItems { ids }
            }
            EditCommand::RouteSegment { from, to, layer } => Command::RouteSegment {
                from: IntPoint::new(from[0], from[1]),
                to: IntPoint::new(to[0], to[1]),
                layer,
            },
            EditCommand::InsertVia {
                at,
                from_layer,
                to_layer,
            } => Command::InsertVia {
                at: IntPoint::new(at[0], at[1]),
                from_layer,
                to_layer,
            },
            EditCommand::MoveComponent {
                component,
                to,
                rotation,
                flip,
            } => Command::MoveComponent {
                component: self
                    .board()
                    .components
                    .get_by_name(&component)
                    .map(|c| c.id)
                    .ok_or_else(|| format!("unknown component '{component}'"))?,
                to: IntPoint::new(to[0], to[1]),
                rotation,
                flip,
            },
            EditCommand::Undo => Command::Undo,
            EditCommand::Redo => Command::Redo,
        })
    }

    fn route_items(&mut self, targets: &[(i32, i32)], stop_when_net_done: bool) -> Response {
        let before = ItemSnapshot::of(self.board());
        self.checkpoint();

        let mut router = ConnectionRouter::new(self.board(), self.loaded.settings.clone());
        let mut attempts = Vec::new();

        for &(id, net) in targets {
            if stop_when_net_done && incomplete_counts(self.board()).get(&net).copied() == Some(0) {
                break;
            }

            let Some(item) = self.board().item(id).cloned() else {
                continue;
            };
            let board = &mut self.loaded.board;
            board.start_marking_changed_area();

            let mut ripped = ItemSet::new();
            let mut attempt = ConnectionAttempt {
                item: &item,
                net_number: net,
                ripped_items: &mut ripped,
                ripup_costs: None,
                pass_no: 1,
                nets_not_to_rip: &[],
            };
            let result = router.route(board, &mut attempt);

            attempts.push(AttemptSummary {
                item: id,
                net: board
                    .rules
                    .nets
                    .get(net)
                    .map_or_else(|| net.to_string(), |n| n.name.clone()),
                state: result.state.name().to_lowercase(),
            });
        }

        Response::Routed {
            attempts,
            diff: self.changed_since(&before),
            unrouted: incomplete_count(self.board()),
        }
    }

    fn route_connection(&mut self, item: i32, net: Option<String>) -> Result<Response, String> {
        let found = self
            .board()
            .item(item)
            .ok_or_else(|| format!("unknown item {item}"))?;

        if !found.is_connectable() {
            return Err(format!("item {item} is not connectable"));
        }

        let nets = match net {
            Some(name) => self.net_numbers(&name)?,
            None => found.net_numbers.clone(),
        };
        let targets: Vec<(i32, i32)> = nets
            .into_iter()
            .filter(|n| found.contains_net(*n))
            .map(|n| (item, n))
            .collect();

        if targets.is_empty() {
            return Err(format!("item {item} is not on that net"));
        }

        Ok(self.route_items(&targets, false))
    }

    fn route_net(&mut self, name: &str) -> Result<Response, String> {
        let nets = self.net_numbers(name)?;
        let mut targets: Vec<(bool, i32, i32)> = self
            .board()
            .items()
            .filter(|i| i.is_connectable())
            .flat_map(|i| {
                let pin = matches!(i.kind, ItemKind::Pin(_));

                nets.iter()
                    .filter(|n| i.contains_net(**n))
                    .map(move |n| (!pin, i.id, *n))
            })
            .collect();
        targets.sort();
        let targets: Vec<(i32, i32)> = targets.into_iter().map(|(_, id, n)| (id, n)).collect();

        Ok(self.route_items(&targets, true))
    }

    pub fn autoroute(
        &mut self,
        job: &JobHandle,
        options: &RouteOptions,
    ) -> Result<JobOutput, String> {
        self.checkpoint();

        let mut settings = self.loaded.settings.clone();
        apply_route_options(&mut settings, options);

        let board = &mut self.loaded.board;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            route_board_with(board, &settings, Some(job.control()))
        }));

        let summary = match outcome {
            Ok(summary) => summary,
            Err(_) => {
                if let Some(previous) = self.undo.pop() {
                    *self.loaded.board = previous;
                }

                return Err("router panicked; the session board was restored".to_string());
            }
        };

        Ok(JobOutput {
            stop_reason: summary.stop_reason.map(|r| format!("{r:?}")),
            ses: Some(self.loaded.result()?),
        })
    }

    fn net_name(&self, net: i32) -> String {
        self.board()
            .rules
            .nets
            .get(net)
            .map_or_else(|| net.to_string(), |n| n.name.clone())
    }

    fn unrouted(&self, limit: Option<usize>, diagnose: bool) -> Response {
        let board = self.board();
        let airlines = all_airlines(board);
        let mm = board_unit_to_um(board) / 1000.0;

        Response::Unrouted {
            total: airlines.len(),
            connections: airlines
                .iter()
                .take(limit.unwrap_or(DEFAULT_LIMIT))
                .map(|a| UnroutedSummary {
                    net: self.net_name(a.net),
                    from_item: a.from_item.id,
                    from: [a.from_corner.x, a.from_corner.y],
                    to_item: a.to_item.id,
                    to: [a.to_corner.x, a.to_corner.y],
                    distance_mm: a.from_corner.distance(a.to_corner) * mm,
                    reason: diagnose.then(|| self.diagnose(a)),
                })
                .collect(),
        }
    }

    fn diagnose(&self, airline: &AirLine) -> String {
        let board = self.board();

        if blocked_airline_count(board, std::slice::from_ref(airline)) > 0 {
            return "pin_blocked: a pin of this connection has no free side".to_string();
        }

        if self.routes_on(board.deep_copy(), airline) {
            return "routable: the router connects it on the current board".to_string();
        }

        let mut alone = board.deep_copy();
        let others = board
            .items()
            .filter(|i| i.is_routable() && !i.contains_net(airline.net))
            .map(|i| i.id)
            .collect();

        if (Command::DeleteItems { ids: others }).apply(&mut alone).is_err() {
            return "unknown".to_string();
        }

        let result = self.route_alone(&mut alone, airline);

        match result.as_ref().map(|r| r.state) {
            Some(AutorouteAttemptState::Routed | AutorouteAttemptState::AlreadyConnected) => {
                "congestion: routes only when the other nets are removed".to_string()
            }
            _ => match result.and_then(|r| r.failure_reason) {
                Some(reason) => format!(
                    "geometry: {}: {}",
                    reason.failure_type.name(),
                    reason.description
                ),
                None => "geometry: no path even with the other nets removed".to_string(),
            },
        }
    }

    fn routes_on(&self, mut board: BasicBoard, airline: &AirLine) -> bool {
        matches!(
            self.route_alone(&mut board, airline).map(|r| r.state),
            Some(AutorouteAttemptState::Routed | AutorouteAttemptState::AlreadyConnected)
        )
    }

    fn route_alone(
        &self,
        board: &mut BasicBoard,
        airline: &AirLine,
    ) -> Option<AutorouteAttemptResult> {
        let item = board.item(airline.from_item.id).cloned()?;
        let mut router = ConnectionRouter::new(board, self.loaded.settings.clone());
        let mut ripped = ItemSet::new();
        let mut attempt = ConnectionAttempt {
            item: &item,
            net_number: airline.net,
            ripped_items: &mut ripped,
            ripup_costs: None,
            pass_no: 1,
            nets_not_to_rip: &[],
        };

        Some(router.route(board, &mut attempt))
    }

    fn net_lengths(&self, net: Option<&str>, limit: Option<usize>) -> Result<Response, String> {
        let board = self.board();
        let wanted = net.map(|n| self.net_numbers(n)).transpose()?;
        let open = incomplete_counts(board);
        let mm = board_unit_to_um(board) / 1000.0;
        let mut nets: BTreeMap<i32, (f64, usize, usize)> = BTreeMap::new();

        for item in board.items() {
            for &n in &item.net_numbers {
                if wanted.as_ref().is_some_and(|w| !w.contains(&n)) {
                    continue;
                }

                let entry = nets.entry(n).or_default();

                match &item.kind {
                    ItemKind::PolylineTrace(trace) => {
                        entry.0 += trace.polyline.length_approx() * mm;
                        entry.1 += 1;
                    }
                    ItemKind::Via(_) => entry.2 += 1,
                    _ => {}
                }
            }
        }

        let mut lengths: Vec<NetLength> = nets
            .into_iter()
            .map(|(n, (length_mm, traces, vias))| NetLength {
                net: self.net_name(n),
                length_mm,
                traces,
                vias,
                unrouted: open.get(&n).copied().unwrap_or(0),
            })
            .collect();
        lengths.sort_by(|a, b| b.length_mm.total_cmp(&a.length_mm));

        Ok(Response::NetLengths {
            total: lengths.len(),
            nets: lengths
                .into_iter()
                .take(limit.unwrap_or(DEFAULT_LIMIT))
                .collect(),
        })
    }

    fn drc(&self, limit: Option<usize>) -> Response {
        let violations = all_clearance_violations(self.board());

        Response::Drc {
            total: violations.len(),
            violations: violations
                .iter()
                .take(limit.unwrap_or(DEFAULT_LIMIT))
                .map(|v| ViolationSummary {
                    items: [v.first_item.id, v.second_item.id],
                    layer: v.layer,
                    expected_clearance: v.expected_clearance,
                    actual_clearance: v.actual_clearance,
                })
                .collect(),
        }
    }

    fn export(&self, format: ExportFormat) -> Result<Response, String> {
        match format {
            ExportFormat::Ses => Ok(Response::File {
                name: format!("{}.ses", self.loaded.design_name()),
                bytes: self.loaded.ses()?,
            }),
            ExportFormat::Kicad => Ok(Response::File {
                name: format!("{}.json", self.loaded.design_name()),
                bytes: self.loaded.kicad_session(),
            }),
        }
    }
}

fn counts(diff: &BoardDiff) -> DiffCounts {
    DiffCounts {
        added: diff.added.len(),
        removed: diff.removed.len(),
        changed: diff.changed.len(),
    }
}

fn int_pair(point: &Point) -> [i32; 2] {
    match point {
        Point::Int(p) => [p.x, p.y],
        Point::Rational(_) => {
            let p = point.to_float();

            [p.x.round() as i32, p.y.round() as i32]
        }
    }
}
