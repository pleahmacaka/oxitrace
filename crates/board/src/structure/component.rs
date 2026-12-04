// ported from: board/model/structure/Component.java

use oxitrace_geometry::{FloatPoint, IntPoint, PlacementTransform, Point, Vector};

use crate::datastructures::Storable;
use crate::java_string::IgnoreCaseName;

#[derive(Clone, Debug)]
pub struct Component {
    pub name: String,
    pub id: i32,
    pub position_fixed: bool,
    lib_package_front: Option<i32>,
    lib_package_back: Option<i32>,
    part_number: Option<String>,
    location: Option<Point>,
    exact_location: Option<FloatPoint>,
    rotation_in_degree: f64,
    logical_part: Option<i32>,
    on_front: bool,
}

fn normalize_degree(mut degree: f64) -> f64 {
    while degree >= 360.0 {
        degree -= 360.0;
    }

    while degree < 0.0 {
        degree += 360.0;
    }

    degree
}

impl Component {
    pub(crate) fn new(
        name: String,
        exact_location: Option<FloatPoint>,
        rotation_in_degree: f64,
        on_front: bool,
        packages: (Option<i32>, Option<i32>),
        id: i32,
        position_fixed: bool,
        part_number: Option<String>,
    ) -> Component {
        Component {
            name,
            location: exact_location.map(|l| Point::Int(l.round())),
            exact_location,
            rotation_in_degree: normalize_degree(rotation_in_degree),
            on_front,
            lib_package_front: packages.0,
            lib_package_back: packages.1,
            id,
            position_fixed,
            part_number,
            logical_part: None,
        }
    }

    pub fn location(&self) -> Option<Point> {
        match self.exact_location {
            Some(exact) => Some(Point::Int(exact.round())),
            None => self.location.clone(),
        }
    }

    pub fn exact_location(&self) -> Option<FloatPoint> {
        self.exact_location
            .or_else(|| self.location.as_ref().map(Point::to_float))
    }

    pub fn placement_transform(&self, rotate_first: bool) -> PlacementTransform {
        PlacementTransform::new(
            self.exact_location().expect("placed component"),
            self.rotation_in_degree,
            !self.on_front,
            rotate_first,
        )
    }

    pub fn restore_pose(&mut self, original: &Component) {
        self.exact_location = original.exact_location;
        self.location = original.location.clone();
        self.rotation_in_degree = original.rotation_in_degree;
        self.on_front = original.on_front;
    }

    pub fn rotation_in_degree(&self) -> f64 {
        self.rotation_in_degree
    }

    pub fn is_placed(&self) -> bool {
        self.exact_location.is_some() || self.location.is_some()
    }

    pub fn placed_on_front(&self) -> bool {
        self.on_front
    }

    pub fn translate_by(&mut self, vector: &Vector) {
        if let Some(exact) = self.exact_location {
            let offset = vector.to_float();
            let moved = FloatPoint::new(exact.x + offset.x, exact.y + offset.y);
            self.exact_location = Some(moved);
            self.location = Some(Point::Int(moved.round()));
        } else if let Some(location) = &self.location {
            let moved = location.translate_by(vector);
            self.exact_location = Some(moved.to_float());
            self.location = Some(moved);
        }
    }

    pub fn turn_90_degree(&mut self, factor: i32, pole: IntPoint, flip_style_rotate_first: bool) {
        if factor == 0 {
            return;
        }

        let signed = if flip_style_rotate_first && !self.on_front {
            -factor
        } else {
            factor
        };
        self.rotation_in_degree =
            normalize_degree(self.rotation_in_degree + f64::from(signed.wrapping_mul(90)));

        if let Some(exact) = self.exact_location {
            let turned = exact.turn_90_degree_around(factor, pole.to_float());
            self.exact_location = Some(turned);
            self.location = Some(Point::Int(turned.round()));
        } else if let Some(location) = &self.location {
            let turned = location.turn_90_degree(factor, &Point::Int(pole));
            self.exact_location = Some(turned.to_float());
            self.location = Some(turned);
        }
    }

    pub fn rotate(&mut self, angle_in_degree: f64, pole: IntPoint, flip_style_rotate_first: bool) {
        if angle_in_degree == 0.0 {
            return;
        }

        if angle_in_degree % 90.0 == 0.0 {
            self.turn_90_degree(
                (angle_in_degree / 90.0) as i32,
                pole,
                flip_style_rotate_first,
            );

            return;
        }

        let turn_angle = if flip_style_rotate_first && !self.on_front {
            360.0 - angle_in_degree
        } else {
            angle_in_degree
        };
        self.rotation_in_degree = normalize_degree(self.rotation_in_degree + turn_angle);

        if let Some(exact) = self.exact_location {
            let rotated = exact.rotate(angle_in_degree.to_radians(), pole.to_float());
            self.exact_location = Some(rotated);
            self.location = Some(Point::Int(rotated.round()));
        } else if let Some(location) = &self.location {
            let rotated = location
                .to_float()
                .rotate(angle_in_degree.to_radians(), pole.to_float())
                .round();
            self.location = Some(Point::Int(rotated));
            self.exact_location = Some(rotated.to_float());
        }
    }

    pub fn change_side(&mut self, pole: IntPoint, flip_style_rotate_first: bool) {
        if !flip_style_rotate_first {
            self.rotation_in_degree = (360.0 - self.rotation_in_degree) % 360.0;
        }

        self.on_front = !self.on_front;

        if let Some(exact) = self.exact_location {
            let mirrored = FloatPoint::new(2.0 * f64::from(pole.x) - exact.x, exact.y);
            self.exact_location = Some(mirrored);
            self.location = Some(Point::Int(mirrored.round()));
        } else if let Some(location) = &self.location {
            let mirrored = location.mirror_vertical(&Point::Int(pole));
            self.exact_location = Some(mirrored.to_float());
            self.location = Some(mirrored);
        }
    }

    pub fn part_number(&self) -> Option<&str> {
        self.part_number.as_deref()
    }

    pub fn logical_part(&self) -> Option<i32> {
        self.logical_part
    }

    pub fn set_logical_part(&mut self, logical_part: Option<i32>) {
        self.logical_part = logical_part;
    }

    pub fn package(&self) -> Option<i32> {
        if self.on_front {
            self.lib_package_front
        } else {
            self.lib_package_back
        }
    }
}

impl Storable for Component {
    type Key = IgnoreCaseName;

    fn key(&self) -> IgnoreCaseName {
        IgnoreCaseName(self.name.clone())
    }
}
