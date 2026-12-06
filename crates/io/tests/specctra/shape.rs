use std::sync::Arc;

use oxitrace_geometry::{Area, IntBox, Shape as BoardShape, TileShape};
use oxitrace_io::{CoordinateTransform, Layer, LayerStructure, Lexer, Shape};

fn layers() -> LayerStructure {
    LayerStructure::new(vec![
        Arc::new(Layer::new("F.Cu", 0, true)),
        Arc::new(Layer::new("B.Cu", 1, true)),
    ])
}

#[test]
fn rectangle_reads_and_transforms() {
    let mut lexer = Lexer::new("(rect B.Cu 10 20.5 -3 4)");
    let shape = Shape::read_scope(&mut lexer, Some(&layers()))
        .unwrap()
        .unwrap();

    assert_eq!(shape.layer().unwrap().no, 1);

    let board = shape
        .transform_to_board(&CoordinateTransform::new(10.0, 0.0, 0.0))
        .unwrap();

    assert!(matches!(
        board,
        BoardShape::Tile(TileShape::Box(b)) if b == IntBox::new(-30, 40, 100, 205)
    ));
}

#[test]
fn area_with_window_becomes_polyline_area() {
    let mut lexer = Lexer::new(
        "keep (rect signal 0 0 100 100) (window (rect signal 10 10 20 20)) (clearance_class c1))",
    );
    let area = Shape::read_area_scope(&mut lexer, Some(&layers()), false)
        .unwrap()
        .unwrap();

    assert_eq!(area.area_name.as_deref(), Some("keep"));
    assert_eq!(area.clearance_class_name.as_deref(), Some("c1"));
    assert_eq!(area.shape_list.len(), 2);

    let board =
        Shape::transform_area_to_board(&area.shape_list, &CoordinateTransform::new(1.0, 0.0, 0.0))
            .unwrap()
            .unwrap();

    assert!(matches!(board, Area::Polyline(_)));
}

#[test]
fn unknown_layer_name_falls_back_to_top_and_bottom() {
    let ls = layers();

    assert_eq!(ls.get_no("Top"), 0);
    assert_eq!(ls.get_no("Bottom_Layer"), 1);
    assert_eq!(ls.get_no("Inner"), -1);
}
