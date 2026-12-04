// ported from: geometry/planar/Line.java

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, Zero};

use crate::GeometryError;
use crate::basics::{CRIT_INT, Side, Signum};
use crate::big::{big, divides, double_value, floor_divide, int_value, java_mod, one, within_crit};
use crate::direction::{Direction, IntDirection};
use crate::float_point::FloatPoint;
use crate::java::round_i32;
use crate::point::{IntPoint, Point, RationalPoint};
use crate::vector::{IntVector, Vector};

#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub a: IntPoint,
    pub b: IntPoint,
    dir: IntDirection,
    identity: u64,
}

const IDENTITIES_PER_THREAD: u64 = 1 << 40;

static NEXT_THREAD_IDENTITY: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static NEXT_IDENTITY: Cell<u64> =
        Cell::new(NEXT_THREAD_IDENTITY.fetch_add(IDENTITIES_PER_THREAD, Ordering::Relaxed));
}

fn next_identity() -> u64 {
    NEXT_IDENTITY.with(|c| {
        let id = c.get();
        c.set(id + 1);

        id
    })
}

fn normalized(v: IntVector) -> IntDirection {
    Direction::of_vector(&Vector::Int(v))
        .as_int()
        .unwrap_or(IntDirection::NULL)
}

impl Line {
    pub fn new(a: IntPoint, b: IntPoint) -> Line {
        Line {
            a,
            b,
            dir: normalized(b.difference_by(a)),
            identity: next_identity(),
        }
    }

    pub fn is_same_object(&self, other: &Line) -> bool {
        self.identity == other.identity
    }

    pub fn from_coordinates(ax: i32, ay: i32, bx: i32, by: i32) -> Line {
        Line::new(IntPoint::new(ax, ay), IntPoint::new(bx, by))
    }

    pub fn from_points(a: &Point, b: &Point) -> Result<Line, GeometryError> {
        if let (Point::Int(a), Point::Int(b)) = (a, b) {
            return Ok(Line::new(*a, *b));
        }

        let (a, b) = integer_support(a, b)?;

        Ok(Line::new(a, b))
    }

    pub fn with_direction(a: &Point, dir: &Direction) -> Result<Line, GeometryError> {
        let b = a.translate_by(&dir.vector());

        if let (Point::Int(pa), Point::Int(pb), Direction::Int(d)) = (a, &b, dir) {
            return Ok(Line {
                a: *pa,
                b: *pb,
                dir: *d,
                identity: next_identity(),
            });
        }

        Line::from_points(a, &b)
    }

    pub fn of(a: &Point, dir: &Direction) -> Result<Line, GeometryError> {
        Line::from_points(a, &a.translate_by(&dir.vector()))
    }

    pub fn cap_at(&self, point: &Point) -> Option<Line> {
        if let Ok(line) = Line::with_direction(point, &self.direction().turn_45_degree(2)) {
            return Some(line);
        }

        if point.is_infinite() {
            return None;
        }

        let (px, py, pz) = point.exact_coordinates();
        let x = floor_divide(&px, &pz);
        let y = floor_divide(&py, &pz);

        for (ox, oy) in [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)] {
            let ax = &x + ox;
            let ay = &y + oy;

            if !within_crit(&ax) || !within_crit(&ay) {
                continue;
            }

            let support = Point::Int(IntPoint::new(int_value(&ax), int_value(&ay)));

            if let Ok(cap) = Line::from_points(point, &support)
                && !self.is_parallel(&cap)
            {
                return Some(cap);
            }
        }

        None
    }

    pub fn id(&self) -> i32 {
        31i32.wrapping_mul(self.a.id()).wrapping_add(self.b.id())
    }

    pub fn fast_equals(&self, other: &Line) -> bool {
        let dx1 = f64::from(other.a.x - self.a.x);
        let dy1 = f64::from(other.a.y - self.a.y);
        let dx2 = f64::from(self.b.x - self.a.x);
        let dy2 = f64::from(self.b.y - self.a.y);

        if dx1 * dy2 - dx2 * dy1 != 0.0 {
            return false;
        }

        self.direction() == other.direction()
    }

    pub fn direction(&self) -> Direction {
        Direction::Int(self.dir)
    }

    pub fn int_direction(&self) -> IntDirection {
        self.dir
    }

    pub fn side_of(&self, point: &Point) -> Side {
        point.side_of_line(self).negate()
    }

    pub fn side_of_int(&self, point: IntPoint) -> Side {
        point.side_of_line(self).negate()
    }

    pub fn side_of_float_tolerance(&self, point: FloatPoint, tolerance: f64) -> Side {
        let det = f64::from(self.b.y - self.a.y) * (point.x - f64::from(self.a.x))
            - f64::from(self.b.x - self.a.x) * (point.y - f64::from(self.a.y));

        if det - tolerance > 0.0 {
            Side::OnTheLeft
        } else if det + tolerance < 0.0 {
            Side::OnTheRight
        } else {
            Side::Collinear
        }
    }

    pub fn side_of_float(&self, point: FloatPoint) -> Side {
        self.side_of_float_tolerance(point, 0.0)
    }

    pub fn side_of_intersection(&self, p1: &Line, p2: &Line) -> Side {
        let approx = p1.intersection_approx(p2);
        let result = self.side_of_float_tolerance(approx, 1.0);

        if result == Side::Collinear {
            return self.side_of(&p1.intersection(p2));
        }

        result
    }

    pub fn signed_distance(&self, point: FloatPoint) -> f64 {
        let dx = f64::from(self.b.x - self.a.x);
        let dy = f64::from(self.b.y - self.a.y);
        let det = dy * (point.x - f64::from(self.a.x)) - dx * (point.y - f64::from(self.a.y));

        det / (dx * dx + dy * dy).sqrt()
    }

    pub fn overlaps(&self, other: &Line) -> bool {
        self.side_of_int(other.a) == Side::Collinear && self.side_of_int(other.b) == Side::Collinear
    }

    pub fn opposite(&self) -> Line {
        Line::new(self.b, self.a)
    }

    pub fn intersection(&self, other: &Line) -> Point {
        let d1 = self.b.difference_by(self.a);
        let d2 = other.b.difference_by(other.a);
        let (sa, oa) = (self.a, other.a);

        let special = if d1.x == 0 {
            if d2.y == 0 {
                Some(IntPoint::new(sa.x, oa.y))
            } else if d2.x == d2.y {
                Some(IntPoint::new(sa.x, oa.y + sa.x - oa.x))
            } else if d2.x == -d2.y {
                Some(IntPoint::new(sa.x, oa.y + oa.x - sa.x))
            } else {
                None
            }
        } else if d1.y == 0 {
            if d2.x == 0 {
                Some(IntPoint::new(oa.x, sa.y))
            } else if d2.x == d2.y {
                Some(IntPoint::new(oa.x + sa.y - oa.y, sa.y))
            } else if d2.x == -d2.y {
                Some(IntPoint::new(oa.x + oa.y - sa.y, sa.y))
            } else {
                None
            }
        } else if d1.x == d1.y {
            if d2.x == 0 {
                Some(IntPoint::new(oa.x, sa.y + oa.x - sa.x))
            } else if d2.y == 0 {
                Some(IntPoint::new(sa.x + oa.y - sa.y, oa.y))
            } else {
                None
            }
        } else if d1.x == -d1.y {
            if d2.x == 0 {
                Some(IntPoint::new(oa.x, sa.y + sa.x - oa.x))
            } else if d2.y == 0 {
                Some(IntPoint::new(sa.x + sa.y - oa.y, oa.y))
            } else {
                None
            }
        } else {
            None
        };

        if let Some(p) = special {
            return Point::Int(p);
        }

        let det1 = big(self.a.determinant(self.b));
        let det2 = big(other.a.determinant(other.b));
        let mut det = big(d2.determinant(d1));
        let mut is_x = &det1 * big(d2.x) - &det2 * big(d1.x);
        let mut is_y = &det1 * big(d2.y) - &det2 * big(d1.y);

        if !det.is_zero() {
            if det.is_negative() {
                det = -det;
                is_x = -is_x;
                is_y = -is_y;
            }

            if divides(&is_x, &det) && divides(&is_y, &det) {
                is_x /= &det;
                is_y /= &det;

                let limit = f64::from(CRIT_INT);

                if double_value(&is_x).abs() <= limit && double_value(&is_y).abs() <= limit {
                    return Point::Int(IntPoint::new(int_value(&is_x), int_value(&is_y)));
                }

                det = one();
            }
        }

        Point::Rational(RationalPoint::new(is_x, is_y, det))
    }

    pub fn intersection_approx(&self, other: &Line) -> FloatPoint {
        let d1x = f64::from(self.b.x - self.a.x);
        let d1y = f64::from(self.b.y - self.a.y);
        let d2x = f64::from(other.b.x - other.a.x);
        let d2y = f64::from(other.b.y - other.a.y);
        let det1 =
            f64::from(self.a.x) * f64::from(self.b.y) - f64::from(self.a.y) * f64::from(self.b.x);
        let det2 = f64::from(other.a.x) * f64::from(other.b.y)
            - f64::from(other.a.y) * f64::from(other.b.x);
        let det = d2x * d1y - d2y * d1x;

        if det == 0.0 {
            let max = f64::from(i32::MAX);

            return FloatPoint::new(max, max);
        }

        FloatPoint::new(
            (d2x * det1 - d1x * det2) / det,
            (d2y * det1 - d1y * det2) / det,
        )
    }

    pub fn perpendicular_projection(&self, point: &Point) -> Point {
        point.perpendicular_projection(self)
    }

    pub fn translate(&self, dist: f64) -> Line {
        let v = self.dir.vector();
        let vxvx = f64::from(v.x) * f64::from(v.x);
        let vyvy = f64::from(v.y) * f64::from(v.y);
        let length = (vxvx + vyvy).sqrt();

        let new_a = if vxvx <= vyvy {
            let rel_x = round_i32((dist * length) / f64::from(v.y));

            IntPoint::new(self.a.x - rel_x, self.a.y)
        } else {
            let rel_y = round_i32((dist * length) / f64::from(v.x));

            IntPoint::new(self.a.x, self.a.y + rel_y)
        };

        Line::new(new_a, new_a.translate_by(v))
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<Line, GeometryError> {
        if *vector == Vector::ZERO {
            return Ok(*self);
        }

        Line::from_points(
            &Point::Int(self.a).translate_by(vector),
            &Point::Int(self.b).translate_by(vector),
        )
    }

    pub fn is_orthogonal(&self) -> bool {
        self.direction().is_orthogonal()
    }

    pub fn is_diagonal(&self) -> bool {
        self.direction().is_diagonal()
    }

    pub fn is_multiple_of_45_degree(&self) -> bool {
        self.direction().is_multiple_of_45_degree()
    }

    pub fn is_parallel(&self, other: &Line) -> bool {
        self.direction().side_of(&other.direction()) == Side::Collinear
    }

    pub fn is_perpendicular(&self, other: &Line) -> bool {
        self.direction()
            .vector()
            .projection(&other.direction().vector())
            == Signum::Zero
    }

    pub fn is_equal_or_opposite(&self, other: &Line) -> bool {
        self.overlaps(other)
    }

    pub fn cos_angle(&self, other: &Line) -> f64 {
        let v1 = Vector::Int(self.b.difference_by(self.a));
        let v2 = Vector::Int(other.b.difference_by(other.a));

        v1.cos_angle(&v2)
    }

    pub fn compare_to(&self, other: &Line) -> i32 {
        let dx1 = self.b.x - self.a.x;
        let dy1 = self.b.y - self.a.y;
        let dx2 = other.b.x - other.a.x;
        let dy2 = other.b.y - other.a.y;

        if dy1 > 0 {
            if dy2 < 0 {
                return -1;
            }

            if dy2 == 0 {
                return if dx2 > 0 { 1 } else { -1 };
            }
        } else if dy1 < 0 {
            if dy2 >= 0 {
                return 1;
            }
        } else {
            if dx1 > 0 {
                return if dy2 != 0 || dx2 < 0 { -1 } else { 0 };
            }

            if dy2 > 0 || dy2 == 0 && dx2 > 0 {
                return 1;
            }

            return if dy2 < 0 { -1 } else { 0 };
        }

        Signum::as_int(f64::from(dx2) * f64::from(dy1) - f64::from(dy2) * f64::from(dx1))
    }

    pub fn function_value_approx(&self, x: f64) -> f64 {
        let p1 = self.a.to_float();
        let p2 = self.b.to_float();
        let dx = p2.x - p1.x;

        if dx == 0.0 {
            return 0.0;
        }

        let dy = p2.y - p1.y;
        let det = p1.x * p2.y - p2.x * p1.y;

        (dy * x - det) / dx
    }

    pub fn function_in_y_value_approx(&self, y: f64) -> f64 {
        let p1 = self.a.to_float();
        let p2 = self.b.to_float();
        let dy = p2.y - p1.y;

        if dy == 0.0 {
            return 0.0;
        }

        let dx = p2.x - p1.x;
        let det = p1.x * p2.y - p2.x * p1.y;

        (dx * y + det) / dy
    }

    pub fn perpendicular_direction(&self, from: &Point) -> Option<Direction> {
        let line_side = self.side_of(from);

        if line_side == Side::Collinear {
            return None;
        }

        let dir1 = self.direction().turn_45_degree(2);
        let dir2 = self.direction().turn_45_degree(6);
        let check1 = from.translate_by(&dir1.vector());

        if self.side_of(&check1) != line_side {
            return Some(dir1);
        }

        let check2 = from.translate_by(&dir2.vector());

        if self.side_of(&check2) != line_side {
            return Some(dir2);
        }

        let nearest = from.to_float().projection_approx(self);

        if nearest.distance_square(check1.to_float()) <= nearest.distance_square(check2.to_float())
        {
            Some(dir1)
        } else {
            Some(dir2)
        }
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> Line {
        let turn = |p: IntPoint| {
            let v = Vector::Int(p.difference_by(pole)).turn_90_degree(factor);

            pole.translate_by(v.as_int().unwrap_or_default())
        };

        Line::new(turn(self.a), turn(self.b))
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> Line {
        let mirror = |p: IntPoint| IntPoint::new(2 * pole.x - p.x, p.y);

        Line::new(mirror(self.b), mirror(self.a))
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> Line {
        let mirror = |p: IntPoint| IntPoint::new(p.x, 2 * pole.y - p.y);

        Line::new(mirror(self.b), mirror(self.a))
    }

    pub fn length(&self) -> f32 {
        let dx = f64::from(self.b.x) - f64::from(self.a.x);
        let dy = f64::from(self.b.y) - f64::from(self.a.y);

        (dx * dx + dy * dy).sqrt() as f32
    }
}

impl PartialEq for Line {
    fn eq(&self, other: &Line) -> bool {
        if self.side_of_int(other.a) != Side::Collinear
            || self.side_of_int(other.b) != Side::Collinear
        {
            return false;
        }

        let d1 = Vector::Int(self.b.difference_by(self.a));
        let d2 = Vector::Int(other.b.difference_by(other.a));

        d1.projection(&d2) == Signum::Positive
    }
}

fn integer_support(first: &Point, second: &Point) -> Result<(IntPoint, IntPoint), GeometryError> {
    if first.is_infinite() || second.is_infinite() {
        return Err(GeometryError::InfinitePoint);
    }

    let (ax, ay, az) = first.exact_coordinates();
    let (bx, by, bz) = second.exact_coordinates();
    let mut dx = &bx * &az - &ax * &bz;
    let mut dy = &by * &az - &ay * &bz;
    let gcd = dx.gcd(&dy);

    if gcd.is_zero() {
        return Err(GeometryError::DegenerateLine);
    }

    dx /= &gcd;
    dy /= &gcd;

    let (constant, remainder) = (&ax * &dy - &ay * &dx).div_rem(&az);

    if !remainder.is_zero() {
        return Err(GeometryError::NoIntegerSupport);
    }

    let (mut x, mut y) = if dx.is_zero() {
        (&constant / &dy, BigInt::zero())
    } else {
        let modulus = dx.abs();
        let inverse = mod_inverse(&java_mod(&dy, &modulus), &modulus)?;
        let x = java_mod(&(&constant * inverse), &modulus);
        let y = (&dy * &x - &constant) / &dx;

        (x, y)
    };

    let mut interval: (Option<BigInt>, Option<BigInt>) = (None, None);
    restrict_support_parameter(&mut interval, &x, &dx)?;
    restrict_support_parameter(&mut interval, &y, &dy)?;

    let (Some(low), Some(high)) = interval else {
        return Err(GeometryError::NoIntegerSupport);
    };

    if low > high {
        return Err(GeometryError::NoIntegerSupport);
    }

    let step = if dx.is_zero() {
        floor_divide(&(&ay - &y * &az), &(&dy * &az))
    } else {
        floor_divide(&(&ax - &x * &az), &(&dx * &az))
    };

    let step = step.max(low).min(high);
    x += &step * &dx;
    y += &step * &dy;

    let first = IntPoint::new(exact_i32(&x)?, exact_i32(&y)?);
    let second = IntPoint::new(exact_i32(&(&x + &dx))?, exact_i32(&(&y + &dy))?);

    Ok((first, second))
}

fn mod_inverse(value: &BigInt, modulus: &BigInt) -> Result<BigInt, GeometryError> {
    if modulus.is_one() {
        return Ok(BigInt::zero());
    }

    value.modinv(modulus).ok_or(GeometryError::NoIntegerSupport)
}

fn exact_i32(value: &BigInt) -> Result<i32, GeometryError> {
    i32::try_from(value).map_err(|_| GeometryError::OutOfRange)
}

fn restrict_support_parameter(
    interval: &mut (Option<BigInt>, Option<BigInt>),
    origin: &BigInt,
    direction: &BigInt,
) -> Result<(), GeometryError> {
    let limit = big(CRIT_INT);
    let low = (-&limit).max(-&limit - direction);
    let high = limit.clone().min(&limit - direction);

    if direction.is_zero() {
        if *origin < low || *origin > high {
            return Err(GeometryError::OutOfRange);
        }

        return Ok(());
    }

    let (start, end) = if direction.is_positive() {
        (&low, &high)
    } else {
        (&high, &low)
    };
    let lower = -floor_divide(&-(start - origin), direction);
    let upper = floor_divide(&(end - origin), direction);

    interval.0 = Some(match interval.0.take() {
        Some(current) => current.max(lower),
        None => lower,
    });

    interval.1 = Some(match interval.1.take() {
        Some(current) => current.min(upper),
        None => upper,
    });

    Ok(())
}
