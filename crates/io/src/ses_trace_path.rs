// ported from: io/specctra/SesTracePath.java

use num_traits::Zero;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::item::Item;
use oxitrace_geometry::{FloatPoint, Point};

use crate::coordinate_transform::CoordinateTransform;
use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::ses_numbers::{self, Fraction};
use crate::ses_writer::SesError;

pub struct SesTracePath {
    coordinates: Vec<Fraction>,
}

impl SesTracePath {
    pub fn from(
        wire: &Item,
        board: &BasicBoard,
        transform: &CoordinateTransform,
        scale: &Fraction,
    ) -> Result<SesTracePath, SesError> {
        let trace = wire.trace().expect("SES wire is a polyline trace");
        let corners = trace.polyline.corners();

        if corners.len() < 2 {
            return Err(SesError(
                "SES trace has fewer than two source corners".to_string(),
            ));
        }

        let exact_point = corners.iter().all(|c| *c == corners[0]);
        let mut snapped = corners.clone();
        let last = corners.len() - 1;

        if !exact_point {
            for (index, start_side) in [(0, true), (last, false)] {
                if let Some(endpoint) = snapped_endpoint(wire, board, start_side) {
                    snapped[index] = Point::Int(endpoint.round());
                }
            }
        }

        let mut encoded = encode(&snapped, transform, scale)?;

        if collapses_segment(&encoded, &corners) {
            encoded = encode(&corners, transform, scale)?;

            if collapses_segment(&encoded, &corners) {
                return Err(SesError(
                    "A nonzero SES segment cannot be represented at floating output precision"
                        .to_string(),
                ));
            }
        }

        Ok(SesTracePath {
            coordinates: encoded,
        })
    }

    pub fn write(
        &self,
        layer: &str,
        width: &Fraction,
        identifier: &IdentifierType,
        file: &mut IndentFileWriter,
    ) -> Result<(), SesError> {
        if !width.is_positive() {
            return Err(SesError(
                "SES trace width must be finite and positive".to_string(),
            ));
        }

        file.start_scope();
        file.write("path ");
        identifier.write(layer, file);
        file.write(" ");
        file.write(&ses_numbers::format(width));

        for [x, y] in self.coordinates.as_chunks::<2>().0 {
            file.new_line();
            file.write(&ses_numbers::format(x));
            file.write(" ");
            file.write(&ses_numbers::format(y));
        }

        file.end_scope();

        Ok(())
    }
}

fn collapses_segment(coordinates: &[Fraction], original: &[Point]) -> bool {
    (1..original.len()).any(|i| {
        original[i - 1] != original[i]
            && coordinates[2 * i - 2].to_f64() == coordinates[2 * i].to_f64()
            && coordinates[2 * i - 1].to_f64() == coordinates[2 * i + 1].to_f64()
    })
}

fn encode(
    corners: &[Point],
    transform: &CoordinateTransform,
    scale: &Fraction,
) -> Result<Vec<Fraction>, SesError> {
    let origin = transform.board_to_dsn_point(FloatPoint::new(0.0, 0.0));
    let base_x = ses_numbers::from_double(origin[0])?;
    let base_y = ses_numbers::from_double(origin[1])?;
    let mut encoded = Vec::with_capacity(corners.len() * 2);

    for corner in corners {
        let (x, y, z) = corner.exact_coordinates();

        if z.is_zero() {
            return Err(SesError("Non-finite SES trace coordinate".to_string()));
        }

        for (value, base) in [(x, &base_x), (y, &base_y)] {
            let coordinate = Fraction::new(value, z.clone()).divide(scale).add(base);
            let approx = coordinate.to_f64();

            if !approx.is_finite() || approx <= i64::MIN as f64 || approx >= i64::MAX as f64 {
                return Err(SesError(
                    "Non-finite or out-of-range SES trace coordinate".to_string(),
                ));
            }

            encoded.push(coordinate);
        }
    }

    Ok(encoded)
}

pub fn snapped_endpoint(wire: &Item, board: &BasicBoard, start_side: bool) -> Option<FloatPoint> {
    let trace = wire.trace()?;
    let corner = if start_side {
        trace.first_corner()
    } else {
        trace.last_corner()
    };
    let corner_float = corner.to_float();
    let contacts = if start_side {
        wire.trace_start_contacts(board)
    } else {
        wire.trace_end_contacts(board)
    };
    let layer = trace.layer;

    for contact in contacts.values() {
        if !contact.is_drill_item() {
            continue;
        }

        let first_layer = contact.first_layer(board);

        if layer < first_layer || layer > contact.last_layer(board) {
            continue;
        }

        let Some(pad_shape) = contact.drill_shape(board, (layer - first_layer) as usize) else {
            continue;
        };
        let center = contact.drill_center_point(board)?.to_float();
        let center_distance = corner_float.distance(center);

        if center_distance <= 0.5 {
            return None;
        }

        if center_distance <= pad_shape.border_distance(center) {
            return Some(center);
        }
    }

    None
}
