use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels,
    Point, Render, ScrollWheelEvent, SharedString, TitlebarOptions, Window, WindowBounds,
    WindowOptions, canvas, div, point, prelude::*, px, rgb, rgba, size,
};
use oxitrace_protocol::transport::Endpoint;
use oxitrace_protocol::{Geometry, ItemView};

use crate::attach::{
    Attachment, BoardModel, Target, connection_label, group, phase_label, state_label,
};

const FONT: &[u8] = include_bytes!("../assets/fonts/Pretendard-Regular.otf");

const FONT_FAMILY: &str = "Pretendard";

const LAYER_COLORS: [u32; 8] = [
    0xdc3c32, 0x326ee6, 0x3cb450, 0xe6aa28, 0xaa46c8, 0x28bec8, 0xe66ea0, 0x8c8c3c,
];

const POLL: Duration = Duration::from_millis(100);

const LOG_LINES: usize = 40;

fn layer_color(layer: usize, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(LAYER_COLORS[layer % LAYER_COLORS.len()]).into();
    color.a = alpha;

    color
}

pub fn run(endpoint: Endpoint, target: Target) {
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(e) = cx.text_system().add_fonts(vec![Cow::Borrowed(FONT)]) {
            eprintln!("oxt view: {e}");
        }

        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("oxitrace 미리보기".into()),
                ..Default::default()
            }),
            focus: true,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };

        if let Err(e) = cx.open_window(options, |_, cx| {
            cx.new(|cx| Viewer::new(Attachment::start(endpoint, target), cx))
        }) {
            eprintln!("oxt view: {e}");
            cx.quit();
        }

        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

struct Viewer {
    attachment: Attachment,
    hidden: BTreeSet<usize>,
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    seen: u64,
}

impl Viewer {
    fn new(attachment: Attachment, cx: &mut Context<Self>) -> Viewer {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;

                let updated = this.update(cx, |viewer, cx| {
                    let revision = viewer.attachment.state().revision;

                    if revision != viewer.seen {
                        viewer.seen = revision;
                        cx.notify();
                    }
                });

                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        Viewer {
            attachment,
            hidden: BTreeSet::new(),
            zoom: 1.0,
            pan: point(px(0.), px(0.)),
            drag: None,
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            seen: 0,
        }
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

    fn status_bar(&self) -> Vec<String> {
        let state = self.attachment.state();
        let mut parts = vec![connection_label(state.connection).to_string()];

        match state.target {
            Target::Job(id) => parts.push(format!("작업 {id}")),
            Target::Session(id) => parts.push(format!("세션 {id}")),
        }

        if let Some(job) = &state.job {
            parts.push(state_label(job.state).to_string());

            if let Some(phase) = job.phase {
                parts.push(format!("{} {}회차", phase_label(phase), job.pass));
            }

            if let Some(unrouted) = job.unrouted {
                parts.push(format!("미배선 {}", group(i64::from(unrouted))));
            }
        }

        if let Some(vias) = state.vias {
            parts.push(format!("비아 {}", group(vias as i64)));
        }

        parts
    }
}

struct Projection {
    centre: Point<Pixels>,
    board_centre: (f64, f64),
    scale: f64,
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

        Projection {
            centre: bounds.center() + pan,
            board_centre: (
                (f64::from(x0) + f64::from(x1)) / 2.0,
                (f64::from(y0) + f64::from(y1)) / 2.0,
            ),
            scale: fit * f64::from(zoom),
        }
    }

    fn point(&self, [x, y]: [i32; 2]) -> Point<Pixels> {
        point(
            self.centre.x + px(((f64::from(x) - self.board_centre.0) * self.scale) as f32),
            self.centre.y - px(((f64::from(y) - self.board_centre.1) * self.scale) as f32),
        )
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
) -> Option<gpui::Path<Pixels>> {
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

fn paint_item(window: &mut Window, projection: &Projection, item: &ItemView, layer: usize) {
    let keepout = item.kind.ends_with("ObstacleArea");
    let conduction = item.kind == "ConductionArea";

    match &item.geometry {
        Geometry::Trace {
            layer: trace_layer,
            width,
            corners,
        } if *trace_layer as usize == layer => {
            if let Some(path) = polygon(projection, corners, false, Some(projection.length(*width)))
            {
                window.paint_path(path, layer_color(layer, 0.85));
            }
        }
        Geometry::Shapes { shapes } => {
            for shape in shapes.iter().filter(|s| s.layer as usize == layer) {
                let path = if keepout {
                    polygon(projection, &shape.points, true, Some(px(1.)))
                } else {
                    polygon(projection, &shape.points, true, None)
                };
                let alpha = match (keepout, conduction) {
                    (true, _) => 0.5,
                    (_, true) => 0.3,
                    _ => 0.75,
                };

                if let Some(path) = path {
                    window.paint_path(path, layer_color(layer, alpha));
                }
            }
        }
        _ => {}
    }
}

fn paint_board(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    board: &BoardModel,
    hidden: &BTreeSet<usize>,
    zoom: f32,
    pan: Point<Pixels>,
) {
    let projection = Projection::new(bounds, board, zoom, pan);

    for layer in (0..board.layers.len()).rev() {
        if hidden.contains(&layer) {
            continue;
        }

        for item in board.items.values() {
            paint_item(window, &projection, item, layer);
        }
    }

    for shape in &board.outline {
        if let Some(path) = polygon(&projection, shape, true, Some(px(1.5))) {
            window.paint_path(path, rgba(0xd0d4d8ff));
        }
    }
}

impl Render for Viewer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (board, connection, log): (Option<Arc<BoardModel>>, _, Vec<String>) = {
            let state = self.attachment.state();
            let log = state.log.iter().rev().take(LOG_LINES).cloned().collect();

            (state.board.clone(), state.connection, log)
        };
        let status = self.status_bar();
        let hidden = self.hidden.clone();
        let (zoom, pan) = (self.zoom, self.pan);
        let canvas_bounds = Rc::clone(&self.canvas_bounds);
        let layers = board.as_ref().map(|b| b.layers.clone()).unwrap_or_default();

        let board_area = match board {
            Some(board) => div().size_full().child(
                canvas(
                    move |bounds, _, _| canvas_bounds.set(bounds),
                    move |bounds, _, window, _| {
                        paint_board(window, bounds, &board, &hidden, zoom, pan);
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
                    crate::attach::Connection::Connecting => "연결 대기",
                    _ => "보드 데이터 없음",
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
                .child(div().size_3().rounded_sm().bg(layer_color(index, 1.0)))
                .child(SharedString::from(name))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.hidden.remove(&index) {
                        this.hidden.insert(index);
                    }

                    cx.notify();
                }))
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
            .child(div().text_sm().text_color(rgb(0x9aa3ad)).child("레이어"))
            .child(div().flex().flex_col().gap_1().children(layer_rows))
            .child(
                div()
                    .id("fit")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(0x2a3038))
                    .hover(|s| s.bg(rgb(0x353c45)))
                    .cursor_pointer()
                    .child("화면 맞춤")
                    .on_click(cx.listener(|this, _, _, cx| this.reset_view(cx))),
            )
            .child(div().text_sm().text_color(rgb(0x9aa3ad)).child("이벤트"))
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
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                let delta = f32::from(e.delta.pixel_delta(px(20.)).y);
                this.zoom_at(e.position, (1.0 + delta * 0.004).clamp(0.5, 2.0), cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, _| {
                    this.drag = Some((e.position, this.pan));
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some((start, pan)) = this.drag {
                    if e.dragging() {
                        this.pan = pan + (e.position - start);
                        cx.notify();
                    } else {
                        this.drag = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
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
