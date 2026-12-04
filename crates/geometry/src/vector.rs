// ported from: geometry/planar/Vector.java, geometry/planar/IntVector.java, geometry/planar/RationalVector.java

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, Zero};

use crate::GeometryError;
use crate::basics::{CRIT_INT, Side, Signum};
use crate::big::{
    add_rational, big, binary_gcd, divides, double_value, int_value, one, sign, within_crit,
};
use crate::direction::{BigIntDirection, Direction, IntDirection};
use crate::float_point::FloatPoint;
use crate::java::abs_i32;
use crate::point::Point;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct IntVector {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug)]
pub struct RationalVector {
    pub x: BigInt,
    pub y: BigInt,
    pub z: BigInt,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Vector {
    Int(IntVector),
    Rational(RationalVector),
}

impl IntVector {
    pub const ZERO: IntVector = IntVector { x: 0, y: 0 };

    pub const fn new(x: i32, y: i32) -> IntVector {
        IntVector { x, y }
    }

    pub fn determinant(self, other: IntVector) -> i64 {
        i64::from(self.x) * i64::from(other.y) - i64::from(self.y) * i64::from(other.x)
    }

    pub(crate) fn side_of_int(self, other: IntVector) -> Side {
        Side::of(f64::from(other.x) * f64::from(self.y) - f64::from(other.y) * f64::from(self.x))
    }

    pub fn to_float(self) -> FloatPoint {
        FloatPoint::new(f64::from(self.x), f64::from(self.y))
    }

    fn to_normalized_direction(self) -> Direction {
        let mut dx = self.x;
        let mut dy = self.y;
        let gcd = binary_gcd(abs_i32(dx), abs_i32(dy));

        if gcd > 1 {
            dx /= gcd;
            dy /= gcd;
        }

        Direction::Int(IntDirection::new(dx, dy))
    }
}

impl RationalVector {
    pub fn new(x: BigInt, y: BigInt, z: BigInt) -> RationalVector {
        if z.is_negative() {
            RationalVector {
                x: -x,
                y: -y,
                z: -z,
            }
        } else {
            RationalVector { x, y, z }
        }
    }

    pub(crate) fn from_int(v: IntVector) -> RationalVector {
        RationalVector {
            x: big(v.x),
            y: big(v.y),
            z: one(),
        }
    }

    fn to_float(&self) -> FloatPoint {
        let zd = double_value(&self.z);

        FloatPoint::new(double_value(&self.x) / zd, double_value(&self.y) / zd)
    }

    fn to_normalized_direction(&self) -> Direction {
        let gcd = self.x.gcd(&self.y);

        if gcd.is_zero() {
            return Direction::NULL;
        }

        let dx = &self.x / &gcd;
        let dy = &self.y / &gcd;

        if within_crit(&dx) && within_crit(&dy) {
            return Direction::Int(IntDirection::new(int_value(&dx), int_value(&dy)));
        }

        Direction::Big(BigIntDirection::new(dx, dy))
    }
}

impl PartialEq for RationalVector {
    fn eq(&self, other: &RationalVector) -> bool {
        crate::big::determinant(&self.x, &other.x, &self.z, &other.z).is_zero()
            && crate::big::determinant(&self.y, &other.y, &self.z, &other.z).is_zero()
    }
}

impl From<IntVector> for Vector {
    fn from(v: IntVector) -> Vector {
        Vector::Int(v)
    }
}

fn rational_parts(v: &Vector) -> (BigInt, BigInt, BigInt) {
    match v {
        Vector::Int(i) => (big(i.x), big(i.y), one()),
        Vector::Rational(r) => (r.x.clone(), r.y.clone(), r.z.clone()),
    }
}

impl Vector {
    pub const ZERO: Vector = Vector::Int(IntVector::ZERO);

    pub fn new(x: i32, y: i32) -> Vector {
        let v = IntVector::new(x, y);

        if abs_i32(x) > CRIT_INT || abs_i32(y) > CRIT_INT {
            return Vector::Rational(RationalVector::from_int(v));
        }

        Vector::Int(v)
    }

    pub fn from_rational(x: BigInt, y: BigInt, z: BigInt) -> Vector {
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
            return Vector::Int(IntVector::new(int_value(&x), int_value(&y)));
        }

        Vector::Rational(RationalVector::new(x, y, z))
    }

    pub fn as_int(&self) -> Option<IntVector> {
        match self {
            Vector::Int(v) => Some(*v),
            Vector::Rational(_) => None,
        }
    }

    pub fn to_integer_exact(&self) -> Result<IntVector, GeometryError> {
        match self {
            Vector::Int(v) => Ok(*v),
            Vector::Rational(_) => {
                let p = Point::ZERO.translate_by(self).to_integer_exact()?;

                Ok(IntVector::new(p.x, p.y))
            }
        }
    }

    pub fn is_zero(&self) -> bool {
        match self {
            Vector::Int(v) => v.x == 0 && v.y == 0,
            Vector::Rational(r) => r.x.is_zero() && r.y.is_zero(),
        }
    }

    pub fn negate(&self) -> Vector {
        match self {
            Vector::Int(v) => Vector::Int(IntVector::new(-v.x, -v.y)),
            Vector::Rational(r) => Vector::Rational(RationalVector::new(-&r.x, -&r.y, r.z.clone())),
        }
    }

    pub fn add(&self, other: &Vector) -> Vector {
        if let (Vector::Int(a), Vector::Int(b)) = (self, other) {
            return Vector::Int(IntVector::new(a.x + b.x, a.y + b.y));
        }

        let (ax, ay, az) = rational_parts(self);
        let (bx, by, bz) = rational_parts(other);
        let r = if let Vector::Int(_) = self {
            add_rational(&bx, &by, &bz, &ax, &ay, &az)
        } else {
            add_rational(&ax, &ay, &az, &bx, &by, &bz)
        };

        Vector::Rational(RationalVector::new(r.x, r.y, r.z))
    }

    pub fn side_of(&self, other: &Vector) -> Side {
        if let (Vector::Int(a), Vector::Int(b)) = (self, other) {
            return a.side_of_int(*b);
        }

        let (ax, ay, _) = rational_parts(self);
        let (bx, by, _) = rational_parts(other);

        Side::of_sign(sign(&(&ay * &bx - &ax * &by)))
    }

    pub fn is_orthogonal(&self) -> bool {
        match self {
            Vector::Int(v) => v.x == 0 || v.y == 0,
            Vector::Rational(r) => r.x.is_zero() || r.y.is_zero(),
        }
    }

    pub fn is_diagonal(&self) -> bool {
        match self {
            Vector::Int(v) => abs_i32(v.x) == abs_i32(v.y),
            Vector::Rational(r) => r.x.abs() == r.y.abs(),
        }
    }

    pub fn is_multiple_of_45_degree(&self) -> bool {
        self.is_orthogonal() || self.is_diagonal()
    }

    pub fn projection(&self, other: &Vector) -> Signum {
        if let (Vector::Int(a), Vector::Int(b)) = (self, other) {
            return Signum::of(f64::from(b.x) * f64::from(a.x) + f64::from(b.y) * f64::from(a.y));
        }

        let (ax, ay, _) = rational_parts(self);
        let (bx, by, _) = rational_parts(other);

        Signum::of_sign(sign(&(&ax * &bx + &ay * &by)))
    }

    pub fn scalar_product(&self, other: &Vector) -> f64 {
        if let (Vector::Int(a), Vector::Int(b)) = (self, other) {
            return f64::from(b.x) * f64::from(a.x) + f64::from(b.y) * f64::from(a.y);
        }

        let v1 = self.to_float();
        let v2 = other.to_float();

        v1.x * v2.x + v1.y * v2.y
    }

    pub fn to_float(&self) -> FloatPoint {
        match self {
            Vector::Int(v) => v.to_float(),
            Vector::Rational(r) => r.to_float(),
        }
    }

    pub fn turn_90_degree(&self, factor: i32) -> Vector {
        let n = factor.rem_euclid(4);

        match self {
            Vector::Int(v) => Vector::Int(match n {
                0 => *v,
                1 => IntVector::new(-v.y, v.x),
                2 => IntVector::new(-v.x, -v.y),
                _ => IntVector::new(v.y, -v.x),
            }),
            Vector::Rational(r) => {
                let z = r.z.clone();

                match n {
                    0 => self.clone(),
                    1 => Vector::Rational(RationalVector::new(-&r.y, r.x.clone(), z)),
                    2 => Vector::Rational(RationalVector::new(-&r.x, -&r.y, z)),
                    _ => Vector::Rational(RationalVector::new(r.y.clone(), -&r.x, z)),
                }
            }
        }
    }

    pub fn mirror_at_y_axis(&self) -> Vector {
        match self {
            Vector::Int(v) => Vector::Int(IntVector::new(-v.x, v.y)),
            Vector::Rational(r) => {
                Vector::Rational(RationalVector::new(-&r.x, r.y.clone(), r.z.clone()))
            }
        }
    }

    pub fn mirror_at_x_axis(&self) -> Vector {
        match self {
            Vector::Int(v) => Vector::Int(IntVector::new(v.x, -v.y)),
            Vector::Rational(r) => {
                Vector::Rational(RationalVector::new(r.x.clone(), -&r.y, r.z.clone()))
            }
        }
    }

    pub fn length_approx(&self) -> f64 {
        self.to_float().size()
    }

    pub fn cos_angle(&self, other: &Vector) -> f64 {
        self.scalar_product(other) / (self.to_float().size() * other.to_float().size())
    }

    pub fn angle_approx_to(&self, other: &Vector) -> f64 {
        let result = self.cos_angle(other).acos();

        if self.side_of(other) == Side::OnTheLeft {
            -result
        } else {
            result
        }
    }

    pub fn angle_approx(&self) -> f64 {
        Vector::Int(IntVector::new(1, 0)).angle_approx_to(self)
    }

    pub fn change_length_approx(&self, length: f64) -> Result<Vector, GeometryError> {
        let scaled = self.to_float().change_size(length);

        if let Vector::Rational(_) = self {
            let limit = f64::from(CRIT_INT);

            if !scaled.x.is_finite()
                || !scaled.y.is_finite()
                || scaled.x.abs() > limit
                || scaled.y.abs() > limit
            {
                return Err(GeometryError::OutOfRange);
            }
        }

        Ok(Vector::Int(
            scaled.round().difference_by(crate::point::IntPoint::ZERO),
        ))
    }

    pub(crate) fn to_normalized_direction(&self) -> Direction {
        match self {
            Vector::Int(v) => v.to_normalized_direction(),
            Vector::Rational(r) => r.to_normalized_direction(),
        }
    }
}
