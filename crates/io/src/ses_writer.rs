// ported from: io/specctra/SesWriter.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::item::{Item, ItemKind};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::{Area, Shape as BoardShape};

use crate::coordinate_transform::CoordinateTransform;
use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::java_double;
use crate::parser::{self, ParserInfo};
use crate::resolution;
use crate::ses_numbers::{self, Fraction};
use crate::ses_trace_path::SesTracePath;
use crate::shape::Layer;

const RESERVED_CHARS: &[&str] = &["(", ")", " ", ";", "-", "_", "/", "~", "{", "}"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SesError(pub String);

impl std::fmt::Display for SesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SesError {}

struct Writer<'a> {
    board: &'a BasicBoard,
    identifier: IdentifierType,
    transform: CoordinateTransform,
    file: IndentFileWriter,
}

pub fn write_ses(
    board: &BasicBoard,
    parser_info: &ParserInfo,
    design_name: &str,
) -> Result<Vec<u8>, SesError> {
    let communication = &board.communication;
    let dsn_to_board_one = communication.dsn_scale_factor.unwrap_or(1.0);
    let scale_factor = dsn_to_board_one / f64::from(communication.resolution);
    let mut w = Writer {
        board,
        identifier: IdentifierType::new(RESERVED_CHARS, &parser_info.string_quote),
        transform: CoordinateTransform::new(scale_factor, 0.0, 0.0),
        file: IndentFileWriter::new(),
    };
    let session_name = design_name.replace(".dsn", ".ses");

    w.file.start_scope_with(false);
    w.file.write("session ");
    w.identifier.write(&session_name, &mut w.file);
    w.file.new_line();
    w.file.write("(base_design ");
    w.identifier.write(design_name, &mut w.file);
    w.file.write(")");
    w.write_placement()?;
    w.write_was_is();
    w.write_routes(parser_info)?;
    w.file.end_scope();

    Ok(w.file.into_bytes())
}

impl Writer<'_> {
    fn scale(&self) -> Result<Fraction, SesError> {
        let communication = &self.board.communication;

        ses_numbers::session_scale(self.board, communication.unit, communication.resolution)
    }

    fn write_resolution(&mut self) {
        let communication = &self.board.communication;

        resolution::write_scope(&mut self.file, communication.unit, communication.resolution);
    }

    fn write_placement(&mut self) -> Result<(), SesError> {
        self.file.start_scope();
        self.file.write("placement");
        self.write_resolution();

        if let Some(packages) = &self.board.library.packages {
            for package_id in 1..=packages.count() as i32 {
                let name = packages.get(package_id).name.clone();

                self.write_components(package_id, &name)?;
            }
        }

        self.file.end_scope();

        Ok(())
    }

    fn write_components(&mut self, package_id: i32, package_name: &str) -> Result<(), SesError> {
        let board = self.board;
        let mut component_found = false;

        for component_id in 1..=board.components.count() as i32 {
            let component = board.components.get(component_id);

            if component.package() != Some(package_id) {
                continue;
            }

            if !board.items().any(|i| i.component_id == component.id) {
                continue;
            }

            if !component_found {
                self.file.start_scope();
                self.file.write("component ");
                self.identifier.write(package_name, &mut self.file);
                component_found = true;
            }

            self.file.new_line();
            self.file.write("(place ");
            self.identifier.write(&component.name, &mut self.file);

            let origin = component
                .exact_location()
                .ok_or_else(|| SesError("component without location".to_string()))?;
            let scale = self.scale()?;

            for value in [origin.x, origin.y] {
                let coordinate = ses_numbers::from_double(value)?.divide(&scale);

                self.file.write(" ");
                self.file.write(&ses_numbers::format(&coordinate));
            }

            self.file.write(if component.placed_on_front() {
                " front "
            } else {
                " back "
            });
            self.file
                .write(&java_double::plain_stripped(component.rotation_in_degree()));

            if component.position_fixed && !host_cad_is_kicad(board) {
                self.file.new_line();
                self.file.write(" (lock_type position)");
            }

            self.file.write(")");
        }

        if component_found {
            self.file.end_scope();
        }

        Ok(())
    }

    fn write_was_is(&mut self) {
        self.file.start_scope();
        self.file.write("was_is");
        self.file.end_scope();
    }

    fn write_routes(&mut self, parser_info: &ParserInfo) -> Result<(), SesError> {
        self.file.start_scope();
        self.file.write("routes ");
        self.write_resolution();
        parser::write_scope(&mut self.file, parser_info, &self.identifier, true);
        self.write_library();
        self.write_network()?;
        self.file.end_scope();

        Ok(())
    }

    fn write_library(&mut self) {
        let board = self.board;
        let mut written: Vec<&str> = Vec::new();

        self.file.start_scope();
        self.file.write("library_out ");

        for i in 0..board.library.via_padstack_count() {
            let Some(padstack) = board.library.via_padstack(i) else {
                continue;
            };

            if written.contains(&padstack.name.as_str()) {
                continue;
            }

            written.push(&padstack.name);

            let layer_count = board.layer_count();
            let first = (0..layer_count).find(|&l| padstack.shape(l).is_some());
            let last = (0..layer_count)
                .rev()
                .find(|&l| padstack.shape(l).is_some());
            let (Some(first), Some(last)) = (first, last) else {
                continue;
            };

            self.file.start_scope();
            self.file.write("padstack ");
            self.identifier.write(&padstack.name, &mut self.file);

            for layer_no in first..=last {
                let Some(shape) = padstack.shape(layer_no) else {
                    continue;
                };
                let layer = self.dsn_layer(layer_no);
                let dsn_shape = self.transform.board_to_dsn_shape_rel(&shape.shape(), layer);

                self.file.start_scope();
                self.file.write("shape");
                dsn_shape.write_scope_int(&mut self.file, &self.identifier);
                self.file.end_scope();
            }

            if !padstack.attach_allowed {
                self.file.new_line();
                self.file.write("(attach off)");
            }

            self.file.end_scope();
        }

        self.file.end_scope();
    }

    fn dsn_layer(&self, layer_no: i32) -> Arc<Layer> {
        let layer = &self.board.layer_structure.layers[layer_no as usize];

        Arc::new(Layer::new(&layer.name, layer_no, layer.is_signal))
    }

    fn write_network(&mut self) -> Result<(), SesError> {
        self.file.start_scope();
        self.file.write("network_out ");

        for net_number in 1..=self.board.rules.nets.max_net_number() {
            self.write_net(net_number)?;
        }

        self.file.end_scope();

        Ok(())
    }

    fn write_net(&mut self, net_number: i32) -> Result<(), SesError> {
        let board = self.board;
        let mut header_written = false;

        for item in board.items() {
            let connectable = matches!(
                item.kind,
                ItemKind::Pin(_)
                    | ItemKind::Via(_)
                    | ItemKind::PolylineTrace(_)
                    | ItemKind::ConductionArea(_)
            );

            if !connectable || !item.contains_net(net_number) || item.fixed_state.is_fix() {
                continue;
            }

            let is_wire = matches!(item.kind, ItemKind::PolylineTrace(_));
            let is_via = matches!(item.kind, ItemKind::Via(_));
            let is_conduction_area = matches!(item.kind, ItemKind::ConductionArea(_))
                && board.layer_structure.layers[item.first_layer(board) as usize].is_signal;

            if !header_written && (is_wire || is_via || is_conduction_area) {
                self.file.start_scope();
                self.file.write("net ");

                if let Some(net) = board.rules.nets.get(net_number) {
                    self.identifier.write(&net.name, &mut self.file);
                }

                header_written = true;
            }

            if is_wire {
                self.write_wire(item)?;
            } else if is_via {
                self.write_via(item)?;
            } else if is_conduction_area {
                self.write_conduction_area(item);
            }
        }

        if header_written {
            self.file.end_scope();
        }

        Ok(())
    }

    fn write_wire(&mut self, item: &Item) -> Result<(), SesError> {
        let board = self.board;
        let trace = item.trace().expect("wire is a polyline trace");
        let layer = &board.layer_structure.layers[trace.layer as usize].name;
        let scale = self.scale()?;
        let width = Fraction::from_int(2 * i64::from(trace.half_width)).divide(&scale);
        let path = SesTracePath::from(item, board, &self.transform, &scale)?;

        self.file.start_scope();
        self.file.write("wire");
        path.write(layer, &width, &self.identifier, &mut self.file)?;
        self.write_fixed_state(item.fixed_state);
        self.file.end_scope();

        Ok(())
    }

    fn write_via(&mut self, item: &Item) -> Result<(), SesError> {
        let board = self.board;
        let ItemKind::Via(via) = &item.kind else {
            unreachable!("write_via takes a via");
        };
        let padstack = item
            .padstack(board)
            .ok_or_else(|| SesError("via without padstack".to_string()))?;
        let center = via.center;
        let scale = self.scale()?;

        self.file.start_scope();
        self.file.write("via ");
        self.identifier.write(&padstack.name, &mut self.file);

        for value in [center.x, center.y] {
            let coordinate = Fraction::from_int(i64::from(value)).divide(&scale);

            self.file.write(" ");
            self.file.write(&ses_numbers::format(&coordinate));
        }

        self.write_fixed_state(item.fixed_state);
        self.file.end_scope();

        Ok(())
    }

    fn write_fixed_state(&mut self, fixed_state: FixedState) {
        if fixed_state <= FixedState::ShoveFixed {
            return;
        }

        self.file.new_line();
        self.file.write(if fixed_state.is_fix() {
            "(type fix)"
        } else {
            "(type protect)"
        });
    }

    fn write_conduction_area(&mut self, item: &Item) {
        let board = self.board;
        let ItemKind::ConductionArea(conduction_area) = &item.kind else {
            unreachable!("write_conduction_area takes a conduction area");
        };

        if item.net_count() != 1 {
            return;
        }

        let Some(area) = conduction_area.area.area(item, board) else {
            return;
        };
        let layer = self.dsn_layer(conduction_area.area.layer);
        let (border, holes): (BoardShape, Vec<BoardShape>) = match area {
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
        };

        self.file.start_scope();
        self.file.write("wire ");
        self.transform
            .board_to_dsn_shape(&border, layer.clone())
            .write_scope_int(&mut self.file, &self.identifier);

        for hole in &holes {
            self.transform
                .board_to_dsn_shape(hole, layer.clone())
                .write_hole_scope(&mut self.file, &self.identifier);
        }

        self.file.end_scope();
    }
}

fn host_cad_is_kicad(board: &BasicBoard) -> bool {
    board
        .communication
        .host_cad
        .as_ref()
        .is_some_and(|h| h.to_lowercase().contains("kicad"))
}
