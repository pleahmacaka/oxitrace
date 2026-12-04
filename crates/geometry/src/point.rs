// ported from: geometry/planar/Point.java, geometry/planar/IntPoint.java, geometry/planar/RationalPoint.java

use std::cmp::Ordering;

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, Zero};

use crate::GeometryError;
use crate::basics::{CRIT_INT, Side};
use crate::big::{add_rational, big, divides, int_value, one, within_crit};
use crate::direction::Direction;
use crate::float_point::FloatPoint;
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::java::abs_i32;
use crate::line::Line;
use crate::vector::{IntVector, RationalVector, Vector};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct IntPoint {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug)]
pub struct RationalPoint {
    pub(crate) x: BigInt,
    pub(crate) y: BigInt,
    pub(crate) z: BigInt,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Point {
    Int(IntPoint),
    Rational(RationalPoint),
}

impl IntPoint {
    pub const ZERO: IntPoint = IntPoint { x: 0, y: 0 };

    pub const fn new(x: i32, y: i32) -> IntPoint {
        IntPoint { x, y }
    }

    pub fn point(self) -> Point {
        Point::Int(self)
    }

    pub fn to_float(self) -> FloatPoint {
        FloatPoint::new(f64::from(self.x), f64::from(self.y))
    }

    pub fn id(self) -> i32 {
        31i32.wrapping_mul(self.x).wrapping_add(self.y)
    }

    pub fn difference_by(self, other: IntPoint) -> IntVector {
        IntVector::new(self.x - other.x, self.y - other.y)
    }

    pub fn translate_by(self, vector: IntVector) -> IntPoint {
        IntPoint::new(self.x + vector.x, self.y + vector.y)
    }

    pub fn determinant(self, other: IntPoint) -> i64 {
        i64::from(self.x) * i64::from(other.y) - i64::from(self.y) * i64::from(other.x)
    }

    pub fn surrounding_box(self) -> IntBox {
        IntBox::from_corners(self, self)
    }

    pub fn surrounding_octagon(self) -> IntOctagon {
        let tmp1 = self.x - self.y;
        let tmp2 = self.x + self.y;

        IntOctagon::new(self.x, self.y, self.x, self.y, tmp1, tmp1, tmp2, tmp2)
    }

    pub fn is_contained_in(self, b: &IntBox) -> bool {
        self.x >= b.ll.x && self.y >= b.ll.y && self.x <= b.ur.x && self.y <= b.ur.y
    }

    pub fn side_of_line(self, line: &Line) -> Side {
        let v1 = self.difference_by(line.a);
        let v2 = line.b.difference_by(line.a);

        v1.side_of_int(v2)
    }

    pub fn perpendicular_projection(self, line: &Line) -> Point {
        let v = line.b.difference_by(line.a);
        let vxvx = big(i64::from(v.x) * i64::from(v.x));
        let vyvy = big(i64::from(v.y) * i64::from(v.y));
        let vxvy = big(i64::from(v.x) * i64::from(v.y));
        let mut denominator = &vxvx + &vyvy;
        let det = big(line.a.determinant(line.b));
        let px = big(self.x);
        let py = big(self.y);

        let mut proj_x = &vxvx * &px + &vxvy * &py + &det * big(v.y);
        let mut proj_y = &vxvy * &px + &vyvy * &py - &det * big(v.x);

        if !denominator.is_zero() {
            if denominator.is_negative() {
                denominator = -denominator;
                proj_x = -proj_x;
                proj_y = -proj_y;
            }

            if divides(&proj_x, &denominator) && divides(&proj_y, &denominator) {
                return Point::Int(IntPoint::new(
                    int_value(&(proj_x / &denominator)),
                    int_value(&(proj_y / &denominator)),
                ));
            }
        }

        Point::Rational(RationalPoint::new(proj_x, proj_y, denominator))
    }

    pub fn signed_area(self, p1: IntPoint, p2: IntPoint) -> f64 {
        let d21 = p2.difference_by(p1);
        let d01 = self.difference_by(p1);

        d21.determinant(d01) as f64
    }

    pub fn distance_square(self, to: IntPoint) -> f64 {
        let dx = f64::from(to.x - self.x);
        let dy = f64::from(to.y - self.y);

        dx * dx + dy * dy
    }

    pub fn distance(self, to: IntPoint) -> f64 {
        self.distance_square(to).sqrt()
    }

    pub fn orthogonal_projection(self, other: IntPoint) -> IntPoint {
        let horizontal = abs_i32(self.x - other.x);
        let vertical = abs_i32(self.y - other.y);

        if horizontal <= vertical {
            IntPoint::new(other.x, self.y)
        } else {
            IntPoint::new(self.x, other.y)
        }
    }

    pub fn fortyfive_degree_projection(self, other: IntPoint) -> IntPoint {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        let diagonal1 = (f64::from(dy) - f64::from(dx)) / 2.0;
        let diagonal2 = (f64::from(dy) + f64::from(dx)) / 2.0;
        let distances = [
            f64::from(abs_i32(dx)),
            f64::from(abs_i32(dy)),
            diagonal1.abs(),
            diagonal2.abs(),
        ];

        let mut min = distances[0];

        for d in &distances[1..] {
            if *d < min {
                min = *d;
            }
        }

        if min == distances[0] {
            IntPoint::new(other.x, self.y)
        } else if min == distances[1] {
            IntPoint::new(self.x, other.y)
        } else if min == distances[2] {
            let value = diagonal2 as i32;

            IntPoint::new(other.x + value, other.y + value)
        } else {
            let value = diagonal1 as i32;

            IntPoint::new(other.x - value, other.y + value)
        }
    }

    pub fn fortyfive_degree_corner(self, to: IntPoint, left_turn: bool) -> Option<IntPoint> {
        let dx = to.x - self.x;
        let dy = to.y - self.y;

        let pick = |left: IntPoint, right: IntPoint| Some(if left_turn { left } else { right });

        if dy > 0 && dy < dx {
            pick(
                IntPoint::new(to.x - dy, self.y),
                IntPoint::new(self.x + dy, to.y),
            )
        } else if dx > 0 && dy > dx {
            pick(
                IntPoint::new(to.x, self.y + dx),
                IntPoint::new(self.x, to.y - dx),
            )
        } else if dx < 0 && dy > -dx {
            pick(
                IntPoint::new(self.x, to.y + dx),
                IntPoint::new(to.x, self.y - dx),
            )
        } else if dy > 0 && dy < -dx {
            pick(
                IntPoint::new(self.x - dy, to.y),
                IntPoint::new(to.x + dy, self.y),
            )
        } else if dy < 0 && dy > dx {
            pick(
                IntPoint::new(to.x - dy, self.y),
                IntPoint::new(self.x + dy, to.y),
            )
        } else if dx < 0 && dy < dx {
            pick(
                IntPoint::new(to.x, self.y + dx),
                IntPoint::new(self.x, to.y - dx),
            )
        } else if dx > 0 && dy < -dx {
            pick(
                IntPoint::new(self.x, to.y + dx),
                IntPoint::new(to.x, self.y - dx),
            )
        } else if dy < 0 && dy > -dx {
            pick(
                IntPoint::new(self.x - dy, to.y),
                IntPoint::new(to.x + dy, self.y),
            )
        } else {
            None
        }
    }

    pub fn ninety_degree_corner(self, to: IntPoint, left_turn: bool) -> Option<IntPoint> {
        let dx = to.x - self.x;
        let dy = to.y - self.y;

        let first = IntPoint::new(to.x, self.y);
        let second = IntPoint::new(self.x, to.y);

        if dx > 0 && dy > 0 || dx < 0 && dy < 0 {
            Some(if left_turn { first } else { second })
        } else if dx < 0 && dy > 0 || dx > 0 && dy < 0 {
            Some(if left_turn { second } else { first })
        } else {
            None
        }
    }
}

impl RationalPoint {
    pub(crate) fn new(x: BigInt, y: BigInt, z: BigInt) -> RationalPoint {
        assert!(!z.is_negative(), "RationalPoint: z is expected to be >= 0");

        RationalPoint { x, y, z }
    }

    pub(crate) fn from_int(p: IntPoint) -> RationalPoint {
        RationalPoint {
            x: big(p.x),
            y: big(p.y),
            z: one(),
        }
    }

    pub fn coordinates(&self) -> (&BigInt, &BigInt, &BigInt) {
        (&self.x, &self.y, &self.z)
    }

    fn floor_coordinate(&self, numerator: &BigInt) -> i32 {
        let (q, r) = numerator.div_rem(&self.z);

        bounded_integer(if r.is_negative() { q - 1 } else { q })
    }

    fn ceil_coordinate(&self, numerator: &BigInt) -> i32 {
        let (q, r) = numerator.div_rem(&self.z);

        bounded_integer(if r.is_positive() { q + 1 } else { q })
    }

    fn side_of(&self, p1: &Point, p2: &Point) -> Side {
        let (ax, ay, az) = p1.exact_coordinates();
        let v1 = add_rational(&self.x, &self.y, &self.z, &-&ax, &-&ay, &az);

        if let (Point::Int(i1), Point::Int(i2)) = (p1, p2) {
            let cross = &v1.y * big(i64::from(i2.x) - i64::from(i1.x))
                - &v1.x * big(i64::from(i2.y) - i64::from(i1.y));

            return Side::of_sign(crate::big::sign(&cross));
        }

        let (bx, by, bz) = p2.exact_coordinates();
        let v2 = add_rational(&bx, &by, &bz, &-&ax, &-&ay, &az);
        let cross = &v1.y * &v2.x - &v1.x * &v2.y;

        Side::of_sign(crate::big::sign(&cross))
    }

    fn perpendicular_projection(&self, line: &Line) -> Point {
        let v = line.b.difference_by(line.a);
        let vxvx = big(i64::from(v.x) * i64::from(v.x));
        let vyvy = big(i64::from(v.y) * i64::from(v.y));
        let vxvy = big(i64::from(v.x) * i64::from(v.y));
        let mut denominator = (&vxvx + &vyvy) * &self.z;
        let det = big(line.a.determinant(line.b));

        let mut proj_x = &vxvx * &self.x + &vxvy * &self.y + &det * big(v.y) * &self.z;
        let mut proj_y = &vxvy * &self.x + &vyvy * &self.y - &det * big(v.x) * &self.z;

        if !denominator.is_zero() {
            if denominator.is_negative() {
                denominator = -denominator;
                proj_x = -proj_x;
                proj_y = -proj_y;
            }

            if divides(&proj_x, &denominator) && divides(&proj_y, &denominator) {
                proj_x /= &denominator;
                proj_y /= &denominator;

                if within_crit(&proj_x) && within_crit(&proj_y) {
                    return Point::Int(IntPoint::new(int_value(&proj_x), int_value(&proj_y)));
                }

                denominator = one();
            }
        }

        Point::Rational(RationalPoint::new(proj_x, proj_y, denominator))
    }
}

impl PartialEq for RationalPoint {
    fn eq(&self, other: &RationalPoint) -> bool {
        crate::big::determinant(&self.x, &other.x, &self.z, &other.z).is_zero()
            && crate::big::determinant(&self.y, &other.y, &self.z, &other.z).is_zero()
    }
}

fn bounded_integer(value: BigInt) -> i32 {
    value
        .clamp(big(i32::MIN), big(i32::MAX))
        .try_into()
        .unwrap_or(0)
}

impl From<IntPoint> for Point {
    fn from(p: IntPoint) -> Point {
        Point::Int(p)
    }
}

impl Point {
    pub const ZERO: Point = Point::Int(IntPoint::ZERO);

    pub fn new(x: i32, y: i32) -> Point {
        let p = IntPoint::new(x, y);

        if abs_i32(x) > CRIT_INT || abs_i32(y) > CRIT_INT {
            return Point::Rational(RationalPoint::from_int(p));
        }

        Point::Int(p)
    }

    pub fn from_rational(x: BigInt, y: BigInt, z: BigInt) -> Point {
        let (mut x, mut y, mut z) = if z.is_negative() {
            (-x, -y, -z)
        } else {
            (x, y, z)
        };

        if divides(&x, &z) && divides(&y, &z) {
            x /= &z;
            y /= &z;
            z = one();
        }

        if z.is_one() && within_crit(&x) && within_crit(&y) {
            return Point::Int(IntPoint::new(int_value(&x), int_value(&y)));
        }

        Point::Rational(RationalPoint::new(x, y, z))
    }

    pub fn as_int(&self) -> Option<IntPoint> {
        match self {
            Point::Int(p) => Some(*p),
            Point::Rational(_) => None,
        }
    }

    pub fn exact_coordinates(&self) -> (BigInt, BigInt, BigInt) {
        match self {
            Point::Int(p) => (big(p.x), big(p.y), one()),
            Point::Rational(r) => (r.x.clone(), r.y.clone(), r.z.clone()),
        }
    }

    pub fn to_integer_exact(&self) -> Result<IntPoint, GeometryError> {
        let r = match self {
            Point::Int(p) => return Ok(*p),
            Point::Rational(r) => r,
        };

        if r.z.is_zero() {
            return Err(GeometryError::InfinitePoint);
        }

        let (qx, rx) = r.x.div_rem(&r.z);
        let (qy, ry) = r.y.div_rem(&r.z);

        if !rx.is_zero() || !ry.is_zero() || !within_crit(&qx) || !within_crit(&qy) {
            return Err(GeometryError::NotIntegerPoint);
        }

        Ok(IntPoint::new(int_value(&qx), int_value(&qy)))
    }

    pub fn translate_by(&self, vector: &Vector) -> Point {
        if *vector == Vector::ZERO {
            return self.clone();
        }

        match (self, vector) {
            (Point::Int(p), Vector::Int(v)) => Point::Int(p.translate_by(*v)),
            (Point::Int(p), Vector::Rational(v)) => Point::Rational(RationalPoint::new(
                &v.z * big(p.x) + &v.x,
                &v.z * big(p.y) + &v.y,
                v.z.clone(),
            )),
            (Point::Rational(p), Vector::Int(v)) => {
                let r = add_rational(&p.x, &p.y, &p.z, &big(v.x), &big(v.y), &one());

                Point::Rational(RationalPoint::new(r.x, r.y, r.z))
            }
            (Point::Rational(p), Vector::Rational(v)) => {
                let r = add_rational(&v.x, &v.y, &v.z, &p.x, &p.y, &p.z);

                Point::Rational(RationalPoint::new(r.x, r.y, r.z))
            }
        }
    }

    pub fn difference_by(&self, other: &Point) -> Vector {
        match (self, other) {
            (Point::Int(p), Point::Int(o)) => Vector::Int(p.difference_by(*o)),
            (Point::Int(p), Point::Rational(o)) => {
                let r = add_rational(&o.x, &o.y, &o.z, &big(-p.x), &big(-p.y), &one());

                Vector::Rational(RationalVector::new(r.x, r.y, r.z)).negate()
            }
            (Point::Rational(p), Point::Int(o)) => {
                let r = add_rational(&p.x, &p.y, &p.z, &big(-o.x), &big(-o.y), &one());

                Vector::Rational(RationalVector::new(r.x, r.y, r.z))
            }
            (Point::Rational(p), Point::Rational(o)) => {
                let r = add_rational(&p.x, &p.y, &p.z, &-&o.x, &-&o.y, &o.z);

                Vector::Rational(RationalVector::new(r.x, r.y, r.z))
            }
        }
    }

    pub fn to_float(&self) -> FloatPoint {
        match self {
            Point::Int(p) => p.to_float(),
            Point::Rational(r) => {
                let zd = crate::big::double_value(&r.z);

                if zd == 0.0 {
                    let max = crate::java::float_max_value();

                    return FloatPoint::new(max, max);
                }

                FloatPoint::new(
                    crate::big::double_value(&r.x) / zd,
                    crate::big::double_value(&r.y) / zd,
                )
            }
        }
    }

    pub fn is_infinite(&self) -> bool {
        match self {
            Point::Int(_) => false,
            Point::Rational(r) => r.z.is_zero(),
        }
    }

    pub fn surrounding_box(&self) -> IntBox {
        match self {
            Point::Int(p) => p.surrounding_box(),
            Point::Rational(r) => IntBox::new(
                r.floor_coordinate(&r.x),
                r.floor_coordinate(&r.y),
                r.ceil_coordinate(&r.x),
                r.ceil_coordinate(&r.y),
            ),
        }
    }

    pub fn surrounding_octagon(&self) -> IntOctagon {
        match self {
            Point::Int(p) => p.surrounding_octagon(),
            Point::Rational(r) => {
                let difference = &r.x - &r.y;
                let sum = &r.x + &r.y;

                IntOctagon::new(
                    r.floor_coordinate(&r.x),
                    r.floor_coordinate(&r.y),
                    r.ceil_coordinate(&r.x),
                    r.ceil_coordinate(&r.y),
                    r.floor_coordinate(&difference),
                    r.ceil_coordinate(&difference),
                    r.floor_coordinate(&sum),
                    r.ceil_coordinate(&sum),
                )
            }
        }
    }

    pub fn is_contained_in(&self, b: &IntBox) -> bool {
        match self {
            Point::Int(p) => p.is_contained_in(b),
            Point::Rational(r) => {
                r.x >= big(b.ll.x) * &r.z
                    && r.y >= big(b.ll.y) * &r.z
                    && r.x <= big(b.ur.x) * &r.z
                    && r.y <= big(b.ur.y) * &r.z
            }
        }
    }

    pub fn side_of_line(&self, line: &Line) -> Side {
        match self {
            Point::Int(p) => p.side_of_line(line),
            Point::Rational(r) => r.side_of(&Point::Int(line.a), &Point::Int(line.b)),
        }
    }

    pub fn side_of(&self, p1: &Point, p2: &Point) -> Side {
        match self {
            Point::Int(_) => {
                let v1 = self.difference_by(p1);
                let v2 = p2.difference_by(p1);

                v1.side_of(&v2)
            }
            Point::Rational(r) => r.side_of(p1, p2),
        }
    }

    pub fn perpendicular_projection(&self, line: &Line) -> Point {
        match self {
            Point::Int(p) => p.perpendicular_projection(line),
            Point::Rational(r) => r.perpendicular_projection(line),
        }
    }

    pub fn perpendicular_direction(&self, line: &Line) -> Direction {
        match self.side_of_line(line) {
            Side::Collinear => Direction::NULL,
            Side::OnTheRight => line.direction().turn_45_degree(2),
            Side::OnTheLeft => line.direction().turn_45_degree(6),
        }
    }

    pub fn compare_x(&self, other: &Point) -> Ordering {
        match (self, other) {
            (Point::Int(p), Point::Int(o)) => p.x.cmp(&o.x),
            (Point::Rational(p), Point::Int(o)) => p.x.cmp(&(&p.z * big(o.x))),
            (Point::Int(_), Point::Rational(_)) => other.compare_x(self).reverse(),
            (Point::Rational(p), Point::Rational(o)) => (&p.x * &o.z).cmp(&(&o.x * &p.z)),
        }
    }

    pub fn compare_y(&self, other: &Point) -> Ordering {
        match (self, other) {
            (Point::Int(p), Point::Int(o)) => p.y.cmp(&o.y),
            (Point::Rational(p), Point::Int(o)) => p.y.cmp(&(&p.z * big(o.y))),
            (Point::Int(_), Point::Rational(_)) => other.compare_y(self).reverse(),
            (Point::Rational(p), Point::Rational(o)) => (&p.y * &o.z).cmp(&(&o.y * &p.z)),
        }
    }

    pub fn compare_xy(&self, other: &Point) -> Ordering {
        self.compare_x(other).then_with(|| self.compare_y(other))
    }

    pub fn turn_90_degree(&self, factor: i32, pole: &Point) -> Point {
        let v = self.difference_by(pole).turn_90_degree(factor);

        pole.translate_by(&v)
    }

    pub fn mirror_vertical(&self, pole: &Point) -> Point {
        let v = self.difference_by(pole).mirror_at_y_axis();

        pole.translate_by(&v)
    }

    pub fn mirror_horizontal(&self, pole: &Point) -> Point {
        let v = self.difference_by(pole).mirror_at_x_axis();

        pole.translate_by(&v)
    }
}
