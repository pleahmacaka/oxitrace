// ported from: core/library/Package.java

use std::cmp::Ordering;

use oxitrace_geometry::{Area, FloatPoint, IntPoint, Shape, Vector};

use crate::java_string;

#[derive(Clone, Debug)]
pub struct PackagePin {
    pub name: String,
    pub padstack_id: i32,
    pub relative_location: Vector,
    pub rotation_in_degree: f64,
    exact_relative_location: FloatPoint,
}

impl PackagePin {
    pub fn new(
        name: String,
        padstack_id: i32,
        relative_location: FloatPoint,
        rotation_in_degree: f64,
    ) -> PackagePin {
        PackagePin {
            name,
            padstack_id,
            rotation_in_degree,
            exact_relative_location: relative_location,
            relative_location: Vector::Int(relative_location.round().difference_by(IntPoint::ZERO)),
        }
    }

    pub fn from_vector(
        name: String,
        padstack_id: i32,
        relative_location: &Vector,
        rotation_in_degree: f64,
    ) -> PackagePin {
        PackagePin::new(
            name,
            padstack_id,
            relative_location.to_float(),
            rotation_in_degree,
        )
    }

    pub fn exact_relative_location(&self) -> FloatPoint {
        self.exact_relative_location
    }
}

#[derive(Clone, Debug)]
pub struct Keepout {
    pub name: String,
    pub area: Option<Area>,
    pub layer: i32,
}

#[derive(Clone, Debug)]
pub struct Package {
    pub name: String,
    pub id: i32,
    pub outline: Option<Vec<Option<Shape>>>,
    pub outline_widths: Option<Vec<f64>>,
    pub outline_is_closed: Option<Vec<bool>>,
    pub keepouts: Vec<Keepout>,
    pub via_keepouts: Vec<Keepout>,
    pub place_keepouts: Vec<Keepout>,
    pub is_front: bool,
    pins: Vec<PackagePin>,
}

#[derive(Clone, Debug)]
pub struct PackageParts {
    pub pins: Vec<PackagePin>,
    pub outline: Option<Vec<Option<Shape>>>,
    pub outline_widths: Option<Vec<f64>>,
    pub outline_is_closed: Option<Vec<bool>>,
    pub keepouts: Vec<Keepout>,
    pub via_keepouts: Vec<Keepout>,
    pub place_keepouts: Vec<Keepout>,
    pub is_front: bool,
}

impl Package {
    pub(crate) fn new(name: String, id: i32, parts: PackageParts) -> Package {
        Package {
            name,
            id,
            pins: parts.pins,
            outline: parts.outline,
            outline_widths: parts.outline_widths,
            outline_is_closed: parts.outline_is_closed,
            keepouts: parts.keepouts,
            via_keepouts: parts.via_keepouts,
            place_keepouts: parts.place_keepouts,
            is_front: parts.is_front,
        }
    }

    pub fn compare_to(&self, other: &Package) -> Ordering {
        java_string::compare_ignore_case(&self.name, &other.name)
            .then_with(|| java_string::compare(&self.name, &other.name))
            .then(self.id.cmp(&other.id))
    }

    pub fn pin(&self, pin_index: usize) -> Option<&PackagePin> {
        self.pins.get(pin_index)
    }

    pub fn pin_index(&self, name: &str) -> Option<usize> {
        self.pins.iter().position(|p| p.name == name)
    }

    pub fn pin_count(&self) -> usize {
        self.pins.len()
    }
}
