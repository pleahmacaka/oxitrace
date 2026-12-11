use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, FocusHandle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, Render, ScrollEvent, SharedString,
    TitlebarOptions, Window, WindowBounds, WindowOptions, canvas, div, point, prelude::*, px, rgb,
    rgba, size,
};
use oxitrace_protocol::transport::Endpoint;
use oxitrace_protocol::{Geometry, ItemView};

use crate::attach::{
    Attachment, BoardModel, Target, connection_label, group, phase_label, state_label,
};
use crate::edit::{Editor, RouteCursor, Tool, pick};

const FONT: &[u8] = include_bytes!("../assets/fonts/Pretendard-Regular.otf");

const FONT_FAMILY: &str = "Pretendard";

const LAYER_COLORS: [u32; 8] = [
    0xdc3c32, 0x326ee6, 0x3cb450, 0xe6aa28, 0xaa46c8, 0x28bec8, 0xe66ea0, 0x8c8c3c,
];

const POLL: Duration = Duration::from_millis(100);

const LOG_LINES: usize = 40;

const PICK_SLACK: f32 = 4.0;
const MIN_PAINTED_PIXELS: f64 = 0.3;

const KEYS: [(&str, &str); 18] = [
    ("V", "Select"),
    ("W", "Route"),
    ("M", "Move part"),
    ("D", "Delete"),
    ("1 ~ 9", "Switch layer, add a via while routing"),
    ("R", "Rotate part"),
    ("F", "Flip part"),
    ("Esc", "End route"),
    ("Delete", "Delete selection"),
    ("Shift+Click", "Add to selection"),
    ("L", "Match lengths of selected nets"),
    ("S", "Swap the two selected pins"),
    ("A", "Show or hide airlines"),
    ("X", "Show or hide violations"),
    ("Ctrl+A", "Select all unfixed items"),
    ("Ctrl+Z", "Undo"),
    ("Ctrl+Y", "Redo"),
    ("Ctrl+S", "Save"),
];

fn layer_color(layer: usize, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(LAYER_COLORS[layer % LAYER_COLORS.len()]).into();
    color.a = alpha;

    color
}

pub fn run(endpoint: Endpoint, target: Target, save_path: Option<PathBuf>) {
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(e) = cx.text_system().add_fonts(vec![Cow::Borrowed(FONT)]) {
            eprintln!("oxt view: {e}");
        }

        let editing = matches!(target, Target::Session(_));
        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(
                    if editing {
                        "oxitrace editor"
                    } else {
                        "oxitrace viewer"
                    }
                    .into(),
                ),
                ..Default::default()
            }),
            focus: true,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };

        let window = cx.open_window(options, move |window, cx| {
            let attachment = Attachment::start(endpoint.clone(), target);
            let editor = match target {
                Target::Session(session) => Some(Editor::start(
                    endpoint.clone(),
                    session,
                    attachment.shared(),
                    save_path.clone(),
                )),
                Target::Job(_) => None,
            };

            cx.new(|cx| Viewer::new(attachment, editor, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(e) = window.await {
                eprintln!("oxt view: {e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();

        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

struct Viewer {
    attachment: Attachment,
    editor: Option<Editor>,
    focus: FocusHandle,
    tool: Tool,
    layer: i32,
    selected: Option<i32>,
    also_selected: BTreeSet<i32>,
    mouse: Option<Point<Pixels>>,
    move_drag: Option<(String, Point<Pixels>)>,
    hidden: BTreeSet<usize>,
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    seen: (u64, u64),
    show_airlines: bool,
    show_violations: bool,
}

impl Viewer {
    fn new(
        attachment: Attachment,
        editor: Option<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Viewer {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;

                let updated = this.update(cx, |viewer, cx| {
                    let seen = viewer.revisions();

                    if seen != viewer.seen {
                        viewer.seen = seen;
                        viewer.follow_route();
                        cx.notify();
                    }
                });

                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        Viewer {
            attachment,
            editor,
            focus,
            tool: Tool::default(),
            layer: 0,
            selected: None,
            also_selected: BTreeSet::new(),
            mouse: None,
            move_drag: None,
            hidden: BTreeSet::new(),
            zoom: 1.0,
            pan: point(px(0.), px(0.)),
            drag: None,
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            seen: (0, 0),
            show_airlines: true,
            show_violations: true,
        }
    }

    fn revisions(&self) -> (u64, u64) {
        let edit = self.editor.as_ref().map_or(0, |e| e.state().revision);

        (self.attachment.state().revision, edit)
    }

    fn route(&self) -> Option<RouteCursor> {
        self.editor.as_ref().and_then(|e| e.state().route)
    }

    fn follow_route(&mut self) {
        if let Some(route) = self.route() {
            self.layer = route.layer;
        }
    }

    fn board(&self) -> Option<Arc<BoardModel>> {
        self.attachment.state().board.clone()
    }

    fn projection(&self, board: &BoardModel) -> Projection {
        Projection::new(self.canvas_bounds.get(), board, self.zoom, self.pan)
    }

    fn picked(&self, position: Point<Pixels>) -> Option<ItemView> {
        let board = self.board()?;
        let projection = self.projection(&board);
        let visible = |layer: i32| !self.hidden.contains(&(layer as usize));
        let slack = f64::from(PICK_SLACK) / projection.scale;

        pick(&board, projection.unproject(position), &visible, slack).cloned()
    }

    fn board_point(&self, position: Point<Pixels>) -> Option<[f64; 2]> {
        let board = self.board()?;

        Some(self.projection(&board).unproject(position))
    }

    fn selected_net_names(&self) -> Vec<String> {
        let Some(board) = self.board() else {
            return Vec::new();
        };
        let names: BTreeSet<String> = self
            .selected
            .iter()
            .chain(&self.also_selected)
            .filter_map(|id| board.items.get(id))
            .flat_map(|item| item.nets.iter().filter_map(|&n| board.net_name(n)))
            .map(str::to_string)
            .collect();

        names.into_iter().collect()
    }

    fn selected_component(&self) -> Option<String> {
        let board = self.board()?;

        board.items.get(&self.selected?)?.component.clone()
    }

    fn reset_view(&mut self, cx: &mut Context<Self>) {
        self.zoom = 1.0;
        self.pan = point(px(0.), px(0.));
        cx.notify();
    }

    fn zoom_at(&mut self, position: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        let bounds = self.canvas_bounds.get();
        let centre = bounds.center() + self.pan;
        let zoom = (self.zoom * factor).clamp(0.2, 400.0);
        let applied = zoom / self.zoom;

        self.pan += (position - centre) * (1.0 - applied);
        self.zoom = zoom;
        cx.notify();
    }

    fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.cancel_route();
        }

        self.tool = tool;
        self.move_drag = None;
        cx.notify();
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let position = e.position;

        match (self.tool, &self.editor) {
            (Tool::Route, Some(editor)) => {
                if let Some([x, y]) = self.board_point(position) {
                    editor.route_click([x.round() as i32, y.round() as i32], self.layer);
                }
            }
            (Tool::Move, Some(_)) => {
                let picked = self.picked(position);
                self.selected = picked.as_ref().map(|i| i.id);
                self.move_drag = picked
                    .and_then(|i| i.component)
                    .map(|name| (name, position));
            }
            (Tool::Delete, Some(editor)) => {
                if let Some(item) = self.picked(position) {
                    editor.delete(vec![item.id]);
                }
            }
            _ if e.modifiers.shift => {
                if let Some(id) = self.picked(position).map(|i| i.id)
                    && !self.also_selected.remove(&id)
                {
                    self.also_selected.insert(id);
                }
            }
            _ => {
                self.selected = self.picked(position).map(|i| i.id);
                self.also_selected.clear();
                self.drag = Some((position, self.pan));
            }
        }

        cx.notify();
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        self.drag = None;

        let Some((name, start)) = self.move_drag.take() else {
            return;
        };
        let moved =
            f32::from((e.position - start).x).abs() + f32::from((e.position - start).y).abs();

        if let (Some(editor), Some(from), Some(to), true) = (
            &self.editor,
            self.board_point(start),
            self.board_point(e.position),
            moved > 3.0,
        ) {
            let delta = [
                (to[0] - from[0]).round() as i32,
                (to[1] - from[1]).round() as i32,
            ];
            editor.move_component(&name, delta, 0.0, false);
        }

        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        let control = e.keystroke.modifiers.control || e.keystroke.modifiers.platform;

        match (control, key) {
            (false, "a") => {
                self.show_airlines = !self.show_airlines;

                return cx.notify();
            }
            (false, "x") => {
                self.show_violations = !self.show_violations;

                return cx.notify();
            }
            (true, "a") => {
                let ids: Vec<i32> = self
                    .board()
                    .map(|b| {
                        b.items
                            .values()
                            .filter(|i| !i.fixed)
                            .map(|i| i.id)
                            .collect()
                    })
                    .unwrap_or_default();
                self.selected = ids.first().copied();
                self.also_selected = ids.into_iter().skip(1).collect();

                return cx.notify();
            }
            _ => {}
        }

        let Some(editor) = &self.editor else {
            return;
        };

        match (control, key) {
            (true, "z") => editor.undo(),
            (true, "y") => editor.redo(),
            (true, "s") => editor.save(),
            (false, "v" | "w" | "m" | "d") => {
                let tool = match key {
                    "w" => Tool::Route,
                    "m" => Tool::Move,
                    "d" => Tool::Delete,
                    _ => Tool::Select,
                };

                return self.set_tool(tool, cx);
            }
            (false, "escape") => {
                editor.cancel_route();
                self.selected = None;
                self.also_selected.clear();
            }
            (false, "delete" | "backspace") => {
                let ids: Vec<i32> = self
                    .selected
                    .take()
                    .into_iter()
                    .chain(std::mem::take(&mut self.also_selected))
                    .collect();

                if !ids.is_empty() {
                    editor.delete(ids);
                }
            }
            (false, "s") => {
                let pins: Vec<i32> = self
                    .selected
                    .iter()
                    .chain(&self.also_selected)
                    .copied()
                    .collect();

                if let [first, second] = pins[..] {
                    editor.swap_pins(first, second);
                }
            }
            (false, "l") => {
                let nets = self.selected_net_names();

                if nets.len() >= 2 {
                    editor.tune(nets);
                }
            }
            (false, "r" | "f") => {
                if let Some(name) = self.selected_component() {
                    let flip = key == "f";
                    editor.move_component(&name, [0, 0], if flip { 0.0 } else { 90.0 }, flip);
                }
            }
            (false, digit) => {
                let layers = self.board().map_or(0, |b| b.layers.len());
                let Some(layer) = digit.parse::<usize>().ok().and_then(|d| d.checked_sub(1)) else {
                    return;
                };

                if layer >= layers {
                    return;
                }

                if editor.state().route.is_some() {
                    editor.change_layer(layer as i32);
                } else {
                    self.layer = layer as i32;
                }
            }
            _ => return,
        }

        cx.notify();
    }

    fn status_bar(&self) -> Vec<String> {
        let state = self.attachment.state();
        let mut parts = vec![connection_label(state.connection).to_string()];

        match state.target {
            Target::Job(id) => parts.push(format!("Job {id}")),
            Target::Session(id) => parts.push(format!("Session {id}")),
        }

        if let Some(job) = &state.job {
            parts.push(state_label(job.state).to_string());

            if let Some(phase) = job.phase {
                parts.push(format!("{} pass {}", phase_label(phase), job.pass));
            }

            if let Some(unrouted) = job.unrouted {
                parts.push(format!("{} unrouted", group(i64::from(unrouted))));
            }
        }

        if let Some(vias) = state.vias {
            parts.push(format!("{} vias", group(vias as i64)));
        }

        if let Some(editor) = &self.editor {
            let layer = state
                .board
                .as_ref()
                .and_then(|b| b.layers.get(self.layer as usize).cloned())
                .unwrap_or_default();
            let edit = editor.state();

            parts.push(self.tool.label().to_string());
            parts.push(format!("Layer {layer}"));

            if edit.route.is_some() {
                parts.push("Routing".to_string());
            }

            if edit.pending > 0 {
                parts.push("Working".to_string());
            }

            if let Some(message) = &edit.message {
                parts.push(message.clone());
            }
        }

        parts
    }
}

struct Projection {
    centre: Point<Pixels>,
    board_centre: (f64, f64),
    scale: f64,
    view: [f64; 4],
}

impl Projection {
    fn new(
        bounds: Bounds<Pixels>,
        board: &BoardModel,
        zoom: f32,
        pan: Point<Pixels>,
    ) -> Projection {
        let [x0, y0, x1, y1] = board.bounds;
        let width = f64::from(x1 - x0).max(1.0);
        let height = f64::from(y1 - y0).max(1.0);
        let fit = (f64::from(f32::from(bounds.size.width)) / width)
            .min(f64::from(f32::from(bounds.size.height)) / height)
            * 0.94;

        let mut projection = Projection {
            centre: bounds.center() + pan,
            board_centre: (
                (f64::from(x0) + f64::from(x1)) / 2.0,
                (f64::from(y0) + f64::from(y1)) / 2.0,
            ),
            scale: (fit * f64::from(zoom)).max(f64::MIN_POSITIVE),
            view: [0.0; 4],
        };
        let [left, top] = projection.unproject(bounds.origin);
        let [right, bottom] = projection.unproject(bounds.bottom_right());
        projection.view = [left, bottom, right, top];

        projection
    }

    fn shifted(&self, offset: Point<Pixels>) -> Projection {
        let [left, bottom, right, top] = self.view;
        let dx = f64::from(f32::from(offset.x)) / self.scale;
        let dy = f64::from(f32::from(offset.y)) / self.scale;

        Projection {
            centre: self.centre + offset,
            board_centre: self.board_centre,
            scale: self.scale,
            view: [left - dx, bottom + dy, right - dx, top + dy],
        }
    }

    fn shows(&self, points: &[[i32; 2]], margin: i32) -> bool {
        let Some(first) = points.first() else {
            return false;
        };
        let (mut x0, mut y0, mut x1, mut y1) = (first[0], first[1], first[0], first[1]);

        for [x, y] in points {
            x0 = x0.min(*x);
            y0 = y0.min(*y);
            x1 = x1.max(*x);
            y1 = y1.max(*y);
        }

        let [left, bottom, right, top] = self.view;
        let margin = f64::from(margin);
        let extent = f64::from((x1 - x0).max(y1 - y0)) + 2.0 * margin;

        f64::from(x1) + margin >= left
            && f64::from(x0) - margin <= right
            && f64::from(y1) + margin >= bottom
            && f64::from(y0) - margin <= top
            && extent * self.scale >= MIN_PAINTED_PIXELS
    }

    fn point(&self, [x, y]: [i32; 2]) -> Point<Pixels> {
        point(
            self.centre.x + px(((f64::from(x) - self.board_centre.0) * self.scale) as f32),
            self.centre.y - px(((f64::from(y) - self.board_centre.1) * self.scale) as f32),
        )
    }

    fn unproject(&self, p: Point<Pixels>) -> [f64; 2] {
        [
            self.board_centre.0 + f64::from(f32::from(p.x - self.centre.x)) / self.scale,
            self.board_centre.1 - f64::from(f32::from(p.y - self.centre.y)) / self.scale,
        ]
    }

    fn length(&self, value: i32) -> Pixels {
        px(((f64::from(value) * self.scale) as f32).max(1.0))
    }
}

fn polygon(
    projection: &Projection,
    points: &[[i32; 2]],
    close: bool,
    stroke: Option<Pixels>,
) -> Option<gpui::Path> {
    if points.len() < 2 {
        return None;
    }

    let mut builder = match stroke {
        Some(width) => PathBuilder::stroke(width),
        None => PathBuilder::fill(),
    };

    for (i, p) in points.iter().enumerate() {
        if i == 0 {
            builder.move_to(projection.point(*p));
        } else {
            builder.line_to(projection.point(*p));
        }
    }

    if close {
        builder.close();
    }

    builder.build().ok()
}

fn paint_item(
    window: &mut Window,
    projection: &Projection,
    item: &ItemView,
    layer: usize,
    highlight: Option<Hsla>,
) {
    let keepout = item.kind.ends_with("ObstacleArea");
    let conduction = item.kind == "ConductionArea";

    match &item.geometry {
        Geometry::Trace {
            layer: trace_layer,
            width,
            corners,
        } if *trace_layer as usize == layer && projection.shows(corners, *width / 2) => {
            if let Some(path) = polygon(projection, corners, false, Some(projection.length(*width)))
            {
                window.paint_path(path, highlight.unwrap_or(layer_color(layer, 0.85)));
            }
        }
        Geometry::Shapes { shapes } => {
            for shape in shapes
                .iter()
                .filter(|s| s.layer as usize == layer && projection.shows(&s.points, 0))
            {
                let path = if keepout || highlight.is_some() {
                    polygon(projection, &shape.points, true, Some(px(1.5)))
                } else {
                    polygon(projection, &shape.points, true, None)
                };
                let alpha = match (keepout, conduction) {
                    (true, _) => 0.5,
                    (_, true) => 0.3,
                    _ => 0.75,
                };

                if let Some(path) = path {
                    window.paint_path(path, highlight.unwrap_or(layer_color(layer, alpha)));
                }
            }
        }
        _ => {}
    }
}

struct Overlay {
    airlines: bool,
    violations: bool,
    drag: Option<Point<Pixels>>,
    selected: BTreeSet<i32>,
    route: Option<RouteCursor>,
    mouse: Option<Point<Pixels>>,
}

fn paint_board(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    board: &BoardModel,
    hidden: &BTreeSet<usize>,
    zoom: f32,
    pan: Point<Pixels>,
    overlay: &Overlay,
) {
    let projection = Projection::new(bounds, board, zoom, pan);
    let highlight: Hsla = rgba(0xf4f6f8f0).into();

    for layer in (0..board.layers.len()).rev() {
        if hidden.contains(&layer) {
            continue;
        }

        for item in board.items.values() {
            paint_item(window, &projection, item, layer, None);
        }
    }

    for shape in &board.outline {
        if let Some(path) = polygon(&projection, shape, true, Some(px(1.5))) {
            window.paint_path(path, rgba(0xd0d4d8ff));
        }
    }

    if overlay.violations {
        for violation in board
            .overlay
            .violations
            .iter()
            .filter(|v| !usize::try_from(v.layer).is_ok_and(|l| hidden.contains(&l)))
        {
            if let Some(path) = polygon(&projection, &violation.points, true, Some(px(2.))) {
                window.paint_path(path, rgba(0xff4d4fff));
            }
        }
    }

    if overlay.airlines {
        for airline in &board.overlay.airlines {
            if let Some(path) = polygon(
                &projection,
                &[airline.from, airline.to],
                false,
                Some(px(1.)),
            ) {
                window.paint_path(path, rgba(0xf2e6a6c0));
            }
        }
    }

    for item in overlay.selected.iter().filter_map(|id| board.items.get(id)) {
        for layer in 0..board.layers.len() {
            paint_item(window, &projection, item, layer, Some(highlight));
        }
    }

    if let Some(offset) = overlay.drag {
        let moved = projection.shifted(offset);
        let ghost: Hsla = rgba(0xf4f6f880).into();

        for item in overlay.selected.iter().filter_map(|id| board.items.get(id)) {
            for layer in 0..board.layers.len() {
                paint_item(window, &moved, item, layer, Some(ghost));
            }
        }
    }

    if let (Some(route), Some(mouse)) = (overlay.route, overlay.mouse) {
        let mut builder = PathBuilder::stroke(px(2.));
        builder.move_to(projection.point(route.end));
        builder.line_to(mouse);

        if let Ok(path) = builder.build() {
            window.paint_path(path, layer_color(route.layer as usize, 1.0));
        }
    }
}

fn button(id: &'static str, label: &'static str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(if active { 0x3d5a80 } else { 0x2a3038 }))
        .hover(|s| s.bg(rgb(0x353c45)))
        .cursor_pointer()
        .child(label)
}

impl Render for Viewer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (board, connection, log): (Option<Arc<BoardModel>>, _, Vec<String>) = {
            let state = self.attachment.state();
            let log = state.log.iter().rev().take(LOG_LINES).cloned().collect();

            (state.board.clone(), state.connection, log)
        };
        let status = self.status_bar();
        let running = self
            .attachment
            .state()
            .job
            .as_ref()
            .is_some_and(|j| !j.state.is_finished());
        let hidden = self.hidden.clone();
        let (zoom, pan) = (self.zoom, self.pan);
        let canvas_bounds = Rc::clone(&self.canvas_bounds);
        let layers = board.as_ref().map(|b| b.layers.clone()).unwrap_or_default();
        let selected_component = self.selected_component();
        let overlay = Overlay {
            airlines: self.show_airlines,
            violations: self.show_violations,
            selected: board
                .as_ref()
                .map(|b| {
                    b.items
                        .values()
                        .filter(|i| {
                            Some(i.id) == self.selected
                                || self.also_selected.contains(&i.id)
                                || (selected_component.is_some()
                                    && i.component == selected_component)
                        })
                        .map(|i| i.id)
                        .collect()
                })
                .unwrap_or_default(),
            route: self.route(),
            mouse: self.mouse,
            drag: self
                .move_drag
                .as_ref()
                .zip(self.mouse)
                .map(|((_, start), mouse)| mouse - *start),
        };

        let board_area = match board {
            Some(board) => div().size_full().child(
                canvas(
                    move |bounds, _, _| canvas_bounds.set(bounds),
                    move |bounds, _, window, _| {
                        paint_board(window, bounds, &board, &hidden, zoom, pan, &overlay);
                    },
                )
                .size_full(),
            ),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0x9aa3ad))
                .child(match connection {
                    crate::attach::Connection::Connecting => "Waiting for the daemon",
                    _ => "No board data",
                }),
        };

        let layer_rows = layers.into_iter().enumerate().map(|(index, name)| {
            let visible = !self.hidden.contains(&index);

            div()
                .id(("layer", index))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0x2a3038)))
                .when(!visible, |s| s.opacity(0.4))
                .when(self.editor.is_some() && index as i32 == self.layer, |s| {
                    s.border_1().border_color(rgb(0x6b7480))
                })
                .child(div().size_3().rounded_sm().bg(layer_color(index, 1.0)))
                .child(SharedString::from(name))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.hidden.remove(&index) {
                        this.hidden.insert(index);
                    }

                    cx.notify();
                }))
        });

        let tools = self.editor.is_some().then(|| {
            let tool_buttons = Tool::ALL.into_iter().map(|tool| {
                button(tool.label(), tool.label(), tool == self.tool)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tool(tool, cx)))
            });
            let actions = [("undo", "Undo"), ("redo", "Redo"), ("save", "Save")]
                .into_iter()
                .map(|(id, label)| {
                    button(id, label, false).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(editor) = &this.editor {
                            match id {
                                "undo" => editor.undo(),
                                "redo" => editor.redo(),
                                _ => editor.save(),
                            }
                        }

                        cx.notify();
                    }))
                });
            let keys = KEYS.into_iter().map(|(key, action)| {
                div()
                    .flex()
                    .justify_between()
                    .child(div().text_color(rgb(0xe6e9ec)).child(key))
                    .child(action)
            });

            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().text_color(rgb(0x9aa3ad)).child("Tools"))
                .child(div().flex().flex_wrap().gap_1().children(tool_buttons))
                .child(div().flex().flex_wrap().gap_1().children(actions))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_xs()
                        .text_color(rgb(0x9aa3ad))
                        .children(keys),
                )
        });

        let panel = div()
            .w(px(260.))
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .bg(rgb(0x1a1e23))
            .border_l_1()
            .border_color(rgb(0x2c3138))
            .children(tools)
            .child(div().text_sm().text_color(rgb(0x9aa3ad)).child("Layers"))
            .child(div().flex().flex_col().gap_1().children(layer_rows))
            .child(div().text_sm().text_color(rgb(0x9aa3ad)).child("View"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        button("fit", "Fit to view", false)
                            .on_click(cx.listener(|this, _, _, cx| this.reset_view(cx))),
                    )
                    .child(button("airlines", "Airlines", self.show_airlines).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.show_airlines = !this.show_airlines;
                            cx.notify();
                        }),
                    ))
                    .child(
                        button("violations", "Violations", self.show_violations).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.show_violations = !this.show_violations;
                                cx.notify();
                            }),
                        ),
                    )
                    .children(running.then(|| {
                        button("stop", "Stop routing", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.attachment.cancel_job();
                                cx.notify();
                            },
                        ))
                    })),
            )
            .child(div().text_sm().text_color(rgb(0x9aa3ad)).child("Events"))
            .child(
                div()
                    .id("log")
                    .flex_1()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(0xc4cbd3))
                    .children(log.into_iter().map(SharedString::from)),
            );

        let canvas_area = div()
            .id("board")
            .flex_1()
            .h_full()
            .overflow_hidden()
            .child(board_area)
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let delta = f32::from(e.delta.pixel_delta(px(20.)).y);
                this.zoom_at(e.position, (1.0 + delta * 0.004).clamp(0.5, 2.0), cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.mouse_down(e, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, e: &MouseDownEvent, _, _| {
                    this.drag = Some((e.position, this.pan));
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.mouse = Some(e.position);

                if let Some((start, pan)) = this.drag {
                    if e.pressed_button.is_some() {
                        this.pan = pan + (e.position - start);
                    } else {
                        this.drag = None;
                    }
                }

                if this.drag.is_some() || this.move_drag.is_some() || this.route().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(e, cx)),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, _, _| this.drag = None),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.key_down(e, cx)))
            .font_family(FONT_FAMILY)
            .bg(rgb(0x14171b))
            .text_color(rgb(0xe6e9ec))
            .text_sm()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .min_h_0()
                    .child(canvas_area)
                    .child(panel),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .px_3()
                    .py_1()
                    .bg(rgb(0x1a1e23))
                    .border_t_1()
                    .border_color(rgb(0x2c3138))
                    .text_color(rgb(0xc4cbd3))
                    .children(status.into_iter().map(SharedString::from)),
            )
    }
}
