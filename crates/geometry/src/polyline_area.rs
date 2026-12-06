// ported from: geometry/planar/PolylineArea.java

use std::mem::discriminant;
use std::sync::OnceLock;

use crate::GeometryError;
use crate::float_point::FloatPoint;
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::point::{IntPoint, Point};
use crate::polyline_shape::{PolylineShape, PolylineShapeOps};
use crate::tile_shape::TileShape;
use crate::vector::Vector;

#[derive(Clone, Debug)]
pub struct PolylineArea {
    pub border: PolylineShape,
    pub holes: Vec<PolylineShape>,
    convex_pieces: OnceLock<Option<Vec<TileShape>>>,
}

impl PolylineArea {
    pub fn new(border: PolylineShape, holes: Vec<PolylineShape>) -> PolylineArea {
        PolylineArea {
            border,
            holes,
            convex_pieces: OnceLock::new(),
        }
    }

    pub fn dimension(&self) -> i32 {
        self.border.dimension()
    }

    pub fn is_bounded(&self) -> bool {
        self.border.is_bounded()
    }

    pub fn is_empty(&self) -> bool {
        self.border.is_empty()
    }

    pub fn is_contained_in(&self, b: &IntBox) -> bool {
        self.border.is_contained_in(b)
    }

    pub fn bounding_box(&self) -> IntBox {
        self.border.bounding_box()
    }

    pub fn bounding_octagon(&self) -> Option<IntOctagon> {
        self.border.bounding_octagon()
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        self.border.contains_float(point) && !self.holes.iter().any(|h| h.contains_float(point))
    }

    pub fn contains(&self, point: &Point) -> bool {
        self.border.contains(point) && !self.holes.iter().any(|h| h.contains_inside(point))
    }

    pub fn nearest_point_approx(&self, from: FloatPoint) -> Option<FloatPoint> {
        let mut min_dist = f64::MAX;
        let mut result = None;

        for piece in self.split_to_convex().unwrap_or(&[]) {
            let nearest = piece.nearest_point_approx(from);
            let distance = nearest.distance_square(from);

            if distance < min_dist {
                min_dist = distance;
                result = Some(nearest);
            }
        }

        result
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<PolylineArea, GeometryError> {
        if *vector == Vector::ZERO {
            return Ok(self.clone());
        }

        let holes = self
            .holes
            .iter()
            .map(|h| h.translate_by(vector))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(PolylineArea::new(self.border.translate_by(vector)?, holes))
    }

    pub fn corner_approx_arr(&self) -> Vec<FloatPoint> {
        let mut result = self.border.corner_approx_arr();

        for hole in &self.holes {
            result.extend(hole.corner_approx_arr());
        }

        result
    }

    pub fn reuse_convex_pieces_of(&self, source: &PolylineArea) {
        let Some(pieces) = source.convex_pieces.get() else {
            return;
        };

        if self.convex_pieces.get().is_some()
            || self.holes.len() != source.holes.len()
            || !same_border(&self.border, &source.border)
            || !self
                .holes
                .iter()
                .zip(&source.holes)
                .all(|(a, b)| same_border(a, b))
        {
            return;
        }

        let _ = self.convex_pieces.set(pieces.clone());
    }

    pub fn split_to_convex(&self) -> Option<&[TileShape]> {
        self.convex_pieces
            .get_or_init(|| self.compute_convex_pieces())
            .as_deref()
    }

    fn compute_convex_pieces(&self) -> Option<Vec<TileShape>> {
        let mut pieces = self.border.split_to_convex()?;

        for hole in &self.holes {
            if hole.dimension() < 2 {
                continue;
            }

            for hole_piece in hole.split_to_convex()? {
                let mut next = Vec::new();

                for divide_piece in &pieces {
                    next.extend(
                        divide_piece
                            .cutout(&hole_piece)
                            .into_iter()
                            .filter(|p| p.dimension() == 2),
                    );
                }

                pieces = next;
            }
        }

        Some(pieces)
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> PolylineArea {
        PolylineArea::new(
            self.border.turn_90_degree(factor, pole),
            self.holes
                .iter()
                .map(|h| h.turn_90_degree(factor, pole))
                .collect(),
        )
    }

    pub fn rotate_approx(&self, angle: f64, pole: FloatPoint) -> PolylineArea {
        PolylineArea::new(
            self.border.rotate_approx(angle, pole),
            self.holes
                .iter()
                .map(|h| h.rotate_approx(angle, pole))
                .collect(),
        )
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> PolylineArea {
        PolylineArea::new(
            self.border.mirror_vertical(pole),
            self.holes.iter().map(|h| h.mirror_vertical(pole)).collect(),
        )
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> PolylineArea {
        PolylineArea::new(
            self.border.mirror_horizontal(pole),
            self.holes
                .iter()
                .map(|h| h.mirror_horizontal(pole))
                .collect(),
        )
    }
}

fn same_border(first: &PolylineShape, second: &PolylineShape) -> bool {
    let same_class = match (first, second) {
        (PolylineShape::Tile(a), PolylineShape::Tile(b)) => discriminant(a) == discriminant(b),
        (PolylineShape::Polygon(_), PolylineShape::Polygon(_)) => true,
        _ => false,
    };

    same_class
        && first.border_line_count() == second.border_line_count()
        && (0..first.border_line_count()).all(|i| first.border_line(i) == second.border_line(i))
}
