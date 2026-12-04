use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::ItemKind;
use oxitrace_geometry::Shape;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

const MAX_SIDE: u32 = 4096;

const LAYER_COLORS: [[u8; 3]; 8] = [
    [220, 60, 50],
    [50, 110, 230],
    [60, 180, 80],
    [230, 170, 40],
    [170, 70, 200],
    [40, 190, 200],
    [230, 110, 160],
    [140, 140, 60],
];

pub fn render_png(board: &BasicBoard, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let (width, height) = (width.clamp(16, MAX_SIDE), height.clamp(16, MAX_SIDE));
    let mut pixmap = Pixmap::new(width, height).ok_or("invalid image size")?;
    pixmap.fill(Color::from_rgba8(20, 24, 28, 255));

    let Some(outline) = board.outline() else {
        return Err("the board has no outline".to_string());
    };
    let bounds = outline.bounding_box(board);
    let (board_w, board_h) = (
        f64::from(bounds.ur.x - bounds.ll.x).max(1.0),
        f64::from(bounds.ur.y - bounds.ll.y).max(1.0),
    );
    let margin = 8.0;
    let scale = ((f64::from(width) - 2.0 * margin) / board_w)
        .min((f64::from(height) - 2.0 * margin) / board_h);
    let to_pixel = |x: f64, y: f64| {
        (
            (margin + (x - f64::from(bounds.ll.x)) * scale) as f32,
            (f64::from(height) - margin - (y - f64::from(bounds.ll.y)) * scale) as f32,
        )
    };

    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };

    for layer in (0..board.layer_count()).rev() {
        let [r, g, b] = LAYER_COLORS[layer as usize % LAYER_COLORS.len()];
        paint.set_color_rgba8(r, g, b, 170);

        for item in board.items() {
            if matches!(
                item.kind,
                ItemKind::BoardOutline(_) | ItemKind::ComponentOutline(_)
            ) || item.obstacle_area().is_some()
            {
                continue;
            }

            for index in 0..item.tile_shape_count(board) {
                if item.shape_layer(board, index) != layer {
                    continue;
                }

                let Some(tile) = item.tile_shape(board, index) else {
                    continue;
                };
                let corners = Shape::Tile(tile).corner_approx_arr();
                let mut path = PathBuilder::new();

                for (i, corner) in corners.iter().enumerate() {
                    let (x, y) = to_pixel(corner.x, corner.y);

                    if i == 0 {
                        path.move_to(x, y);
                    } else {
                        path.line_to(x, y);
                    }
                }

                path.close();

                if let Some(path) = path.finish() {
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
    }

    let (x0, y0) = to_pixel(f64::from(bounds.ll.x), f64::from(bounds.ur.y));
    let (x1, y1) = to_pixel(f64::from(bounds.ur.x), f64::from(bounds.ll.y));

    if let Some(rect) = Rect::from_ltrb(x0, y0, x1, y1) {
        paint.set_color_rgba8(200, 200, 200, 255);
        let path = PathBuilder::from_rect(rect);
        pixmap.stroke_path(
            &path,
            &paint,
            &Stroke::default(),
            Transform::identity(),
            None,
        );
    }

    pixmap.encode_png().map_err(|e| e.to_string())
}
