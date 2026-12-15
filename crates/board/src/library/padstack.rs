// ported from: core/library/Padstack.java

use std::cmp::Ordering;

use oxitrace_geometry::{Direction, TileShape};

use super::convex_shape::ConvexShape;
use super::pad_oval::PadOval;
use crate::java_string;

#[derive(Clone, Debug)]
pub struct Padstack {
    pub name: String,
    pub id: i32,
    pub attach_allowed: bool,
    pub placed_absolute: bool,
    shapes: Vec<Option<ConvexShape>>,
    auxiliary_shapes: Option<Vec<Option<Vec<ConvexShape>>>>,
    ovals: Option<Vec<Option<PadOval>>>,
    pub has_non_convex_geometry: bool,
    pub hole_only: bool,
    explicit_drill_radius: Option<f64>,
    derived_drill_radius: f64,
}

fn digits_and_dots(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect()
}

fn parse_double(s: &str) -> Option<f64> {
    digits_and_dots(s).parse().ok()
}

fn java_split(s: &str, separator: char) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split(separator).collect();

    while parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }

    if parts == [""] && !s.is_empty() {
        parts.clear();
    }

    parts
}

impl Padstack {
    pub(crate) fn new(
        name: String,
        id: i32,
        shapes: Vec<Option<ConvexShape>>,
        auxiliary_shapes: Option<Vec<Option<Vec<ConvexShape>>>>,
        is_drillable: bool,
        placed_absolute: bool,
    ) -> Padstack {
        let mut padstack = Padstack {
            name,
            id,
            attach_allowed: is_drillable,
            placed_absolute,
            shapes,
            auxiliary_shapes,
            ovals: None,
            has_non_convex_geometry: false,
            hole_only: false,
            explicit_drill_radius: None,
            derived_drill_radius: 0.0,
        };
        padstack.derived_drill_radius = padstack
            .drill_radius_from_name()
            .unwrap_or_else(|| padstack.smallest_radius() * 0.45);

        padstack
    }

    pub fn compare_to(&self, other: &Padstack) -> Ordering {
        java_string::compare_ignore_case(&self.name, &other.name)
            .then_with(|| java_string::compare(&self.name, &other.name))
            .then(self.id.cmp(&other.id))
    }

    pub fn explicit_drill_radius(&self) -> Option<f64> {
        self.explicit_drill_radius
    }

    pub fn set_explicit_drill_radius(&mut self, radius: Option<f64>) {
        self.explicit_drill_radius = radius;
    }

    pub fn drill_radius(&self) -> f64 {
        self.explicit_drill_radius
            .unwrap_or(self.derived_drill_radius)
    }

    fn drill_radius_from_name(&self) -> Option<f64> {
        let name = self.name.as_str();
        let colon = name.find(':')?;
        let drill_str = match name[colon..].find('_') {
            Some(offset) if offset > 0 => &name[colon + 1..colon + offset],
            _ => &name[colon + 1..],
        };
        let drill_dia = parse_double(drill_str)?;
        let last_underscore = name[..=colon].rfind('_')?;
        let outer_str = &name[last_underscore + 1..colon];

        let outer_dia = if outer_str.contains('x') {
            let parts = java_split(outer_str, 'x');
            let w = parse_double(parts.first()?)?;
            let h = parse_double(parts.get(1)?)?;

            w.min(h)
        } else {
            parse_double(outer_str)?
        };

        if outer_dia > 0.0 {
            let actual_outer_radius = self.smallest_radius();

            if actual_outer_radius > 0.0 {
                return Some(actual_outer_radius * (drill_dia / outer_dia));
            }
        }

        None
    }

    pub fn smallest_radius(&self) -> f64 {
        let mut min_radius = f64::MAX;

        for shape in self.shapes.iter().flatten() {
            let b = shape.bounding_box();
            let radius = f64::from(b.width().min(b.height())) / 2.0;

            if radius < min_radius {
                min_radius = radius;
            }
        }

        if min_radius == f64::MAX {
            0.0
        } else {
            min_radius
        }
    }

    pub fn shape(&self, layer: i32) -> Option<&ConvexShape> {
        usize::try_from(layer)
            .ok()
            .and_then(|l| self.shapes.get(l))
            .and_then(Option::as_ref)
    }

    pub fn shapes(&self) -> &[Option<ConvexShape>] {
        &self.shapes
    }

    pub fn oval(&self, layer: i32) -> Option<PadOval> {
        let ovals = self.ovals.as_ref()?;

        usize::try_from(layer)
            .ok()
            .and_then(|l| ovals.get(l).copied().flatten())
    }

    pub fn set_ovals(&mut self, ovals: Option<Vec<Option<PadOval>>>) {
        self.ovals = ovals;
    }

    pub fn auxiliary_shapes(&self, layer: i32) -> Option<&[ConvexShape]> {
        let aux = self.auxiliary_shapes.as_ref()?;

        usize::try_from(layer)
            .ok()
            .and_then(|l| aux.get(l))
            .and_then(Option::as_deref)
    }

    pub fn has_auxiliary_shapes(&self) -> bool {
        self.auxiliary_shapes
            .as_ref()
            .is_some_and(|aux| aux.iter().flatten().any(|a| !a.is_empty()))
    }

    pub fn has_non_convex_geometry(&self) -> bool {
        self.has_non_convex_geometry || self.has_auxiliary_shapes()
    }

    pub fn from_layer(&self) -> i32 {
        self.shapes.iter().take_while(|s| s.is_none()).count() as i32
    }

    pub fn to_layer(&self) -> i32 {
        self.shapes.len() as i32
            - 1
            - self.shapes.iter().rev().take_while(|s| s.is_none()).count() as i32
    }

    pub fn board_layer_count(&self) -> usize {
        self.shapes.len()
    }

    pub fn trace_exit_directions(&self, layer: i32, factor: f64) -> Vec<Direction> {
        let mut result = Vec::new();

        let Some(shape) = self.shape(layer) else {
            return result;
        };

        if !matches!(
            shape,
            ConvexShape::Tile(TileShape::Box(_) | TileShape::Octagon(_))
        ) {
            return result;
        }

        let b = shape.bounding_box();
        let (width, height) = (f64::from(b.width()), f64::from(b.height()));
        let all_dirs = width.max(height) < factor * width.min(height);

        if all_dirs || width >= height {
            result.push(Direction::RIGHT);
            result.push(Direction::LEFT);
        }

        if all_dirs || width <= height {
            result.push(Direction::UP);
            result.push(Direction::DOWN);
        }

        result
    }
}
