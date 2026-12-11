// ported from: io/specctra/parser/WriteScopeParameter.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_geometry::{Area, Shape as BoardShape};

use crate::coordinate_transform::CoordinateTransform;
use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::shape::Layer;

const RESERVED_CHARS: &[&str] = &["(", ")", " ", ";", "-", "_"];

pub(crate) struct WriteScopeParameter<'a> {
    pub board: &'a BasicBoard,
    pub file: IndentFileWriter,
    pub coordinate_transform: CoordinateTransform,
    pub compat_mode: bool,
    pub identifier: IdentifierType,
}

impl<'a> WriteScopeParameter<'a> {
    pub fn new(board: &'a BasicBoard, string_quote: &str, compat_mode: bool) -> Self {
        let scale_factor = board.communication.dsn_scale_factor.unwrap_or(1.0);

        WriteScopeParameter {
            board,
            file: IndentFileWriter::new(),
            coordinate_transform: CoordinateTransform::new(scale_factor, 0.0, 0.0),
            compat_mode,
            identifier: IdentifierType::new(RESERVED_CHARS, string_quote),
        }
    }

    pub fn write_identifier(&mut self, name: &str) {
        self.identifier.write(name, &mut self.file);
    }

    pub fn dsn_layer(&self, layer_no: i32) -> Arc<Layer> {
        let layer = &self.board.layer_structure.layers[layer_no as usize];

        Arc::new(Layer::new(&layer.name, layer_no, layer.is_signal))
    }

    pub fn clearance_class_name(&self, index: usize) -> &'a str {
        self.board
            .rules
            .clearance_matrix
            .name(index)
            .unwrap_or_default()
    }

    pub fn write_area(&mut self, area: &Area, layer: Arc<Layer>) {
        let (border, holes) = border_and_holes(area);
        let transform = self.coordinate_transform;

        transform
            .board_to_dsn_shape(&border, layer.clone())
            .write_scope(&mut self.file, &self.identifier);

        for hole in &holes {
            transform
                .board_to_dsn_shape(hole, layer.clone())
                .write_hole_scope(&mut self.file, &self.identifier);
        }
    }
}

fn border_and_holes(area: &Area) -> (BoardShape, Vec<BoardShape>) {
    match area {
        Area::Shape(shape) => (shape.clone(), Vec::new()),
        Area::Polyline(polyline_area) => (
            BoardShape::from(polyline_area.border.clone()),
            polyline_area
                .holes
                .iter()
                .cloned()
                .map(BoardShape::from)
                .collect(),
        ),
    }
}
