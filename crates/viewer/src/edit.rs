use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use oxitrace_protocol::transport::{Client, Endpoint};
use oxitrace_protocol::{
    ComponentSummary, EditCommand, ExportFormat, Geometry, ItemView, Request, Response, SessionId,
    SessionOp, TuneGroupSpec,
};

use crate::attach::{BoardModel, ViewState};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Select,
    Route,
    Move,
    Delete,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Select, Tool::Route, Tool::Move, Tool::Delete];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Route => "Route",
            Tool::Move => "Move part",
            Tool::Delete => "Delete",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteCursor {
    pub end: [i32; 2],
    pub layer: i32,
    pub placed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct EditState {
    pub route: Option<RouteCursor>,
    pub components: Vec<ComponentSummary>,
    pub pending: usize,
    pub message: Option<String>,
    pub saved: Option<PathBuf>,
    pub revision: u64,
}

const UNREACHABLE: &str = "Cannot reach the daemon. Check that it is running.";

enum Job {
    Edit(EditCommand),
    RouteTo([i32; 2]),
    Via(i32),
    Components,
    Save,
    Tune(Vec<String>),
}

impl Job {
    fn refusal(&self) -> Option<&'static str> {
        match self {
            Job::RouteTo(_) => Some("No route to that point. Pick another point."),
            Job::Via(_) => Some("Cannot place a via here. Try another point."),
            Job::Edit(EditCommand::MoveComponent { .. }) => {
                Some("Cannot move the part. Check whether it is fixed and the clearance rules.")
            }
            Job::Edit(EditCommand::DeleteItems { .. }) => Some("Cannot delete the items."),
            Job::Edit(EditCommand::SwapPins { .. }) => {
                Some("Cannot swap the pins. Select two equivalent, unconnected pins.")
            }
            Job::Edit(EditCommand::Undo) => Some("Nothing to undo."),
            Job::Edit(EditCommand::Redo) => Some("Nothing to redo."),
            Job::Tune(_) => Some("Cannot match the lengths. Select traces of two or more nets."),
            _ => None,
        }
    }
}

pub struct Editor {
    jobs: mpsc::Sender<Job>,
    edit: Arc<Mutex<EditState>>,
}

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

impl Editor {
    pub fn start(
        endpoint: Endpoint,
        session: SessionId,
        view: Arc<Mutex<ViewState>>,
        save_path: Option<PathBuf>,
    ) -> Editor {
        let (jobs, received) = mpsc::channel();
        let edit = Arc::new(Mutex::new(EditState::default()));
        let worker = Worker {
            endpoint,
            session,
            view,
            edit: Arc::clone(&edit),
            save_path,
        };

        thread::spawn(move || {
            for job in received {
                worker.run(job);
            }
        });

        let editor = Editor { jobs, edit };
        editor.send(Job::Components);

        editor
    }

    pub fn state(&self) -> MutexGuard<'_, EditState> {
        lock(&self.edit)
    }

    fn send(&self, job: Job) {
        let mut state = lock(&self.edit);
        state.pending += 1;
        state.revision += 1;
        drop(state);

        let _ = self.jobs.send(job);
    }

    pub fn route_click(&self, point: [i32; 2], layer: i32) {
        let started = {
            let mut state = lock(&self.edit);

            if state.route.is_none() {
                state.route = Some(RouteCursor {
                    end: point,
                    layer,
                    placed: false,
                });
                state.revision += 1;

                false
            } else {
                true
            }
        };

        if started {
            self.send(Job::RouteTo(point));
        }
    }

    pub fn change_layer(&self, to_layer: i32) {
        if lock(&self.edit).route.is_some() {
            self.send(Job::Via(to_layer));
        }
    }

    pub fn cancel_route(&self) {
        let mut state = lock(&self.edit);
        state.route = None;
        state.revision += 1;
    }

    pub fn swap_pins(&self, first: i32, second: i32) {
        self.send(Job::Edit(EditCommand::SwapPins { first, second }));
    }

    pub fn tune(&self, nets: Vec<String>) {
        self.send(Job::Tune(nets));
    }

    pub fn delete(&self, ids: Vec<i32>) {
        self.send(Job::Edit(EditCommand::DeleteItems { ids }));
    }

    pub fn move_component(&self, name: &str, delta: [i32; 2], rotation: f64, flip: bool) {
        let location = lock(&self.edit)
            .components
            .iter()
            .find(|c| c.name == name)
            .and_then(|c| c.location);

        let Some([x, y]) = location else {
            return self.fail(format!("Part {name} has no known position."));
        };

        self.send(Job::Edit(EditCommand::MoveComponent {
            component: name.to_string(),
            to: [x + delta[0], y + delta[1]],
            rotation,
            flip,
        }));
    }

    pub fn undo(&self) {
        self.cancel_route();
        self.send(Job::Edit(EditCommand::Undo));
    }

    pub fn redo(&self) {
        self.cancel_route();
        self.send(Job::Edit(EditCommand::Redo));
    }

    pub fn save(&self) {
        self.send(Job::Save);
    }

    fn fail(&self, message: String) {
        let mut state = lock(&self.edit);
        state.message = Some(message);
        state.revision += 1;
    }
}

struct Worker {
    endpoint: Endpoint,
    session: SessionId,
    view: Arc<Mutex<ViewState>>,
    edit: Arc<Mutex<EditState>>,
    save_path: Option<PathBuf>,
}

impl Worker {
    fn request(&self, op: SessionOp) -> Result<Response, String> {
        let request = Request::Session {
            session: self.session,
            op,
        };
        let response = Client::connect(&self.endpoint)
            .and_then(|mut c| c.request(&request))
            .map_err(|_| UNREACHABLE.to_string())?;

        match response {
            Response::Error { message } => Err(message),
            response => Ok(response),
        }
    }

    fn run(&self, job: Job) {
        let refusal = job.refusal();
        let outcome = match job {
            Job::Edit(command) => self.edit(command).map(|_| None),
            Job::RouteTo(point) => self.route_to(point),
            Job::Via(layer) => self.via(layer),
            Job::Components => self.components().map(|_| None),
            Job::Save => self.save(),
            Job::Tune(nets) => self.tune(nets),
        };

        let mut state = lock(&self.edit);
        state.pending = state.pending.saturating_sub(1);
        state.revision += 1;

        match outcome {
            Ok(message) => state.message = message,
            Err(message) => {
                state.message = Some(match refusal {
                    Some(text) if message != UNREACHABLE => text.to_string(),
                    _ => message,
                })
            }
        }
    }

    fn edit(&self, command: EditCommand) -> Result<Response, String> {
        let moved = matches!(
            command,
            EditCommand::MoveComponent { .. } | EditCommand::Undo | EditCommand::Redo
        );
        let response = self.request(SessionOp::Edit { command })?;

        if let Response::Edited { changes, .. } = &response {
            let mut view = lock(&self.view);
            let mut model = view.board.as_deref().cloned().unwrap_or_default();
            model.apply(changes.clone());
            view.board = Some(Arc::new(model));
            view.revision += 1;
        }

        if moved {
            self.components()?;
        }

        Ok(response)
    }

    fn route_to(&self, point: [i32; 2]) -> Result<Option<String>, String> {
        let Some(cursor) = lock(&self.edit).route else {
            return Ok(None);
        };
        let command = EditCommand::RouteSegment {
            from: cursor.end,
            to: point,
            layer: cursor.layer,
        };

        match self.edit(command) {
            Ok(Response::Edited {
                route: Some(step), ..
            }) => {
                let mut state = lock(&self.edit);
                state.route = (!step.completed).then_some(RouteCursor {
                    end: step.end,
                    layer: step.layer,
                    placed: true,
                });

                Ok(step.completed.then(|| "Route complete".to_string()))
            }
            Ok(_) => Ok(None),
            Err(message) => {
                let mut state = lock(&self.edit);

                if !cursor.placed && state.route == Some(cursor) {
                    state.route = None;
                }

                Err(message)
            }
        }
    }

    fn via(&self, to_layer: i32) -> Result<Option<String>, String> {
        let Some(cursor) = lock(&self.edit).route else {
            return Ok(None);
        };
        let command = EditCommand::InsertVia {
            at: cursor.end,
            from_layer: cursor.layer,
            to_layer,
        };

        if let Response::Edited {
            route: Some(step), ..
        } = self.edit(command)?
        {
            lock(&self.edit).route = Some(RouteCursor {
                end: step.end,
                layer: step.layer,
                placed: true,
            });
        }

        Ok(None)
    }

    fn tune(&self, nets: Vec<String>) -> Result<Option<String>, String> {
        let Response::Tuned { results, .. } = self.request(SessionOp::Tune {
            groups: vec![TuneGroupSpec {
                name: "selection".to_string(),
                nets,
                tolerance_mm: None,
                target_mm: None,
                style: None,
            }],
            layer_heights_mm: Vec::new(),
            layer_delays_ps_per_mm: Vec::new(),
        })?
        else {
            return Err("No length matching result received.".to_string());
        };

        if let Response::Board { board } = self.request(SessionOp::View)? {
            let mut view = lock(&self.view);
            view.board = Some(Arc::new(BoardModel::from_view(board)));
            view.revision += 1;
        }

        let longest = results.iter().map(|r| r.after_mm).fold(0.0, f64::max);
        let shortest = results.iter().map(|r| r.after_mm).fold(f64::MAX, f64::min);

        Ok(Some(format!(
            "Matched {} nets: {:.2} to {:.2} mm",
            results.len(),
            shortest,
            longest
        )))
    }

    fn components(&self) -> Result<(), String> {
        if let Response::Components { components, .. } = self.request(SessionOp::Components {
            limit: Some(usize::MAX),
        })? {
            lock(&self.edit).components = components;
        }

        Ok(())
    }

    fn save(&self) -> Result<Option<String>, String> {
        let Response::File { name, bytes } = self.request(SessionOp::Export {
            format: ExportFormat::Ses,
        })?
        else {
            return Err("No export result received.".to_string());
        };
        let path = self
            .save_path
            .clone()
            .unwrap_or_else(|| PathBuf::from(name));
        std::fs::write(&path, bytes)
            .map_err(|e| format!("Cannot save to {}. {e}", path.display()))?;
        lock(&self.edit).saved = Some(path.clone());

        Ok(Some(format!("Saved {}", path.display())))
    }
}

fn segment_distance(p: [f64; 2], a: [i32; 2], b: [i32; 2]) -> f64 {
    let (ax, ay) = (f64::from(a[0]), f64::from(a[1]));
    let (dx, dy) = (f64::from(b[0]) - ax, f64::from(b[1]) - ay);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((p[0] - ax) * dx + (p[1] - ay) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };

    (p[0] - (ax + t * dx)).hypot(p[1] - (ay + t * dy))
}

fn polygon_contains(points: &[[i32; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;

    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        let (ay, by) = (f64::from(a[1]), f64::from(b[1]));

        if (ay > p[1]) != (by > p[1]) {
            let x = f64::from(a[0]) + (p[1] - ay) / (by - ay) * f64::from(b[0] - a[0]);

            if p[0] < x {
                inside = !inside;
            }
        }
    }

    inside
}

fn hits(item: &ItemView, point: [f64; 2], visible: &dyn Fn(i32) -> bool, slack: f64) -> bool {
    match &item.geometry {
        Geometry::Trace {
            layer,
            width,
            corners,
        } => {
            visible(*layer)
                && corners
                    .windows(2)
                    .any(|w| segment_distance(point, w[0], w[1]) <= f64::from(*width) / 2.0 + slack)
        }
        Geometry::Shapes { shapes } => shapes
            .iter()
            .any(|s| visible(s.layer) && s.points.len() > 2 && polygon_contains(&s.points, point)),
        Geometry::None => false,
    }
}

pub fn pick<'a>(
    board: &'a BoardModel,
    point: [f64; 2],
    visible: &dyn Fn(i32) -> bool,
    slack: f64,
) -> Option<&'a ItemView> {
    let rank = |item: &ItemView| match item.kind.as_str() {
        "PolylineTrace" => 0,
        "Via" => 1,
        "Pin" => 2,
        "ConductionArea" => 4,
        _ => 3,
    };

    board
        .items
        .values()
        .filter(|i| hits(i, point, visible, slack))
        .min_by_key(|i| rank(i))
}
