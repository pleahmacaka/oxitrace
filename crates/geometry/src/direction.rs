// ported from: geometry/planar/Direction.java, geometry/planar/IntDirection.java, geometry/planar/BigIntDirection.java, geometry/planar/FortyfiveDegreeDirection.java

use num_bigint::BigInt;
use num_traits::{Signed, Zero};

use crate::basics::{Side, Signum};
use crate::big::{big, one, sign};
use crate::java::{abs_i32, round_i32};
use crate::point::Point;
use crate::vector::{IntVector, RationalVector, Vector};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct IntDirection {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigIntDirection {
    pub(crate) x: BigInt,
    pub(crate) y: BigInt,
}

#[derive(Clone, Debug)]
pub enum Direction {
    Int(IntDirection),
    Big(BigIntDirection),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FortyfiveDegreeDirection {
    Right,
    Right45,
    Up,
    Up45,
    Left,
    Left45,
    Down,
    Down45,
}

impl FortyfiveDegreeDirection {
    pub const ALL: [FortyfiveDegreeDirection; 8] = [
        FortyfiveDegreeDirection::Right,
        FortyfiveDegreeDirection::Right45,
        FortyfiveDegreeDirection::Up,
        FortyfiveDegreeDirection::Up45,
        FortyfiveDegreeDirection::Left,
        FortyfiveDegreeDirection::Left45,
        FortyfiveDegreeDirection::Down,
        FortyfiveDegreeDirection::Down45,
    ];

    pub fn direction(self) -> IntDirection {
        match self {
            FortyfiveDegreeDirection::Right => IntDirection::RIGHT,
            FortyfiveDegreeDirection::Right45 => IntDirection::RIGHT45,
            FortyfiveDegreeDirection::Up => IntDirection::UP,
            FortyfiveDegreeDirection::Up45 => IntDirection::UP45,
            FortyfiveDegreeDirection::Left => IntDirection::LEFT,
            FortyfiveDegreeDirection::Left45 => IntDirection::LEFT45,
            FortyfiveDegreeDirection::Down => IntDirection::DOWN,
            FortyfiveDegreeDirection::Down45 => IntDirection::DOWN45,
        }
    }
}

fn compare_signs(x1: i32, y1: i32, x2: i32, y2: i32) -> Option<i32> {
    if y1 > 0 {
        if y2 < 0 {
            return Some(-1);
        }

        if y2 == 0 {
            return Some(if x2 > 0 { 1 } else { -1 });
        }
    } else if y1 < 0 {
        if y2 >= 0 {
            return Some(1);
        }
    } else {
        if x1 > 0 {
            if y2 != 0 || x2 < 0 {
                return Some(-1);
            }

            return Some(0);
        }

        if y2 > 0 || y2 == 0 && x2 > 0 {
            return Some(1);
        }

        if y2 < 0 {
            return Some(-1);
        }

        return Some(0);
    }

    None
}

impl IntDirection {
    pub const NULL: IntDirection = IntDirection::new(0, 0);

    pub const RIGHT: IntDirection = IntDirection::new(1, 0);

    pub const RIGHT45: IntDirection = IntDirection::new(1, 1);

    pub const UP: IntDirection = IntDirection::new(0, 1);

    pub const UP45: IntDirection = IntDirection::new(-1, 1);

    pub const LEFT: IntDirection = IntDirection::new(-1, 0);

    pub const LEFT45: IntDirection = IntDirection::new(-1, -1);

    pub const DOWN: IntDirection = IntDirection::new(0, -1);

    pub const DOWN45: IntDirection = IntDirection::new(1, -1);

    pub(crate) const fn new(x: i32, y: i32) -> IntDirection {
        IntDirection { x, y }
    }

    pub fn direction(self) -> Direction {
        Direction::Int(self)
    }

    pub fn vector(self) -> IntVector {
        IntVector::new(self.x, self.y)
    }

    pub(crate) fn compare_int(self, other: IntDirection) -> i32 {
        if let Some(result) = compare_signs(self.x, self.y, other.x, other.y) {
            return result;
        }

        Signum::as_int(
            f64::from(other.x) * f64::from(self.y) - f64::from(other.y) * f64::from(self.x),
        )
    }

    pub fn determinant(self, other: IntDirection) -> f64 {
        f64::from(self.x) * f64::from(other.y) - f64::from(self.y) * f64::from(other.x)
    }

    pub fn turn_45_degree(self, factor: i32) -> IntDirection {
        let (x, y) = (self.x, self.y);

        match factor.rem_euclid(8) {
            0 => IntDirection::new(x, y),
            1 => IntDirection::new(x - y, x + y),
            2 => IntDirection::new(-y, x),
            3 => IntDirection::new(-x - y, x - y),
            4 => IntDirection::new(-x, -y),
            5 => IntDirection::new(y - x, -x - y),
            6 => IntDirection::new(y, -x),
            _ => IntDirection::new(x + y, y - x),
        }
    }
}

impl BigIntDirection {
    pub(crate) fn new(x: BigInt, y: BigInt) -> BigIntDirection {
        BigIntDirection { x, y }
    }

    fn from_int(d: IntDirection) -> BigIntDirection {
        BigIntDirection::new(big(d.x), big(d.y))
    }

    fn compare_big(&self, other: &BigIntDirection) -> i32 {
        if let Some(result) =
            compare_signs(sign(&self.x), sign(&self.y), sign(&other.x), sign(&other.y))
        {
            return result;
        }

        sign(&(&self.y * &other.x - &self.x * &other.y))
    }
}

impl PartialEq for Direction {
    fn eq(&self, other: &Direction) -> bool {
        let same_kind = matches!(
            (self, other),
            (Direction::Int(_), Direction::Int(_)) | (Direction::Big(_), Direction::Big(_))
        );

        same_kind
            && self.side_of(other) == Side::Collinear
            && self.vector().projection(&other.vector()) == Signum::Positive
    }
}

impl From<IntDirection> for Direction {
    fn from(d: IntDirection) -> Direction {
        Direction::Int(d)
    }
}

impl Direction {
    pub const NULL: Direction = Direction::Int(IntDirection::NULL);

    pub const RIGHT: Direction = Direction::Int(IntDirection::RIGHT);

    pub const RIGHT45: Direction = Direction::Int(IntDirection::RIGHT45);

    pub const UP: Direction = Direction::Int(IntDirection::UP);

    pub const UP45: Direction = Direction::Int(IntDirection::UP45);

    pub const LEFT: Direction = Direction::Int(IntDirection::LEFT);

    pub const LEFT45: Direction = Direction::Int(IntDirection::LEFT45);

    pub const DOWN: Direction = Direction::Int(IntDirection::DOWN);

    pub const DOWN45: Direction = Direction::Int(IntDirection::DOWN45);

    pub fn of_vector(vector: &Vector) -> Direction {
        vector.to_normalized_direction()
    }

    pub fn between(from: &Point, to: &Point) -> Option<Direction> {
        if from == to {
            return None;
        }

        Some(Direction::of_vector(&to.difference_by(from)))
    }

    pub fn approx(angle: f64) -> Direction {
        let scale = 10000.0;
        let x = round_i32(angle.cos() * scale);
        let y = round_i32(angle.sin() * scale);

        Direction::of_vector(&Vector::Int(IntVector::new(x, y)))
    }

    pub fn as_int(&self) -> Option<IntDirection> {
        match self {
            Direction::Int(d) => Some(*d),
            Direction::Big(_) => None,
        }
    }

    pub fn vector(&self) -> Vector {
        match self {
            Direction::Int(d) => Vector::Int(d.vector()),
            Direction::Big(d) => {
                Vector::Rational(RationalVector::new(d.x.clone(), d.y.clone(), one()))
            }
        }
    }

    pub fn is_orthogonal(&self) -> bool {
        match self {
            Direction::Int(d) => d.x == 0 || d.y == 0,
            Direction::Big(d) => d.x.is_zero() || d.y.is_zero(),
        }
    }

    pub fn is_diagonal(&self) -> bool {
        match self {
            Direction::Int(d) => abs_i32(d.x) == abs_i32(d.y),
            Direction::Big(d) => d.x.abs() == d.y.abs(),
        }
    }

    pub fn is_multiple_of_45_degree(&self) -> bool {
        self.is_orthogonal() || self.is_diagonal()
    }

    pub fn turn_45_degree(&self, factor: i32) -> Direction {
        match self {
            Direction::Int(d) => Direction::Int(d.turn_45_degree(factor)),
            Direction::Big(d) => {
                let (x, y) = (&d.x, &d.y);
                let (rx, ry) = match factor.rem_euclid(8) {
                    0 => (x.clone(), y.clone()),
                    1 => (x - y, x + y),
                    2 => (-y, x.clone()),
                    3 => (-x - y, x - y),
                    4 => (-x, -y),
                    5 => (y - x, -x - y),
                    6 => (y.clone(), -x),
                    _ => (x + y, y - x),
                };

                Direction::of_vector(&Vector::Rational(RationalVector::new(rx, ry, one())))
            }
        }
    }

    pub fn opposite(&self) -> Direction {
        match self {
            Direction::Int(d) => Direction::Int(IntDirection::new(-d.x, -d.y)),
            Direction::Big(d) => Direction::Big(BigIntDirection::new(-&d.x, -&d.y)),
        }
    }

    pub fn side_of(&self, other: &Direction) -> Side {
        self.vector().side_of(&other.vector())
    }

    pub fn projection(&self, other: &Direction) -> Signum {
        self.vector().projection(&other.vector())
    }

    pub fn middle_approx(&self, other: &Direction) -> Direction {
        let v1 = self.vector().to_float();
        let v2 = other.vector().to_float();
        let length1 = v1.size();
        let length2 = v2.size();
        let x = v1.x / length1 + v2.x / length2;
        let y = v1.y / length1 + v2.y / length2;
        let scale = 1000.0;

        Direction::of_vector(&Vector::Int(IntVector::new(
            round_i32(x * scale),
            round_i32(y * scale),
        )))
    }

    pub fn compare_to(&self, other: &Direction) -> i32 {
        match (self, other) {
            (Direction::Int(a), Direction::Int(b)) => -b.compare_int(*a),
            (Direction::Big(a), Direction::Big(b)) => -b.compare_big(a),
            (Direction::Int(a), Direction::Big(b)) => {
                -b.compare_big(&BigIntDirection::from_int(*a))
            }
            (Direction::Big(a), Direction::Int(b)) => a.compare_big(&BigIntDirection::from_int(*b)),
        }
    }

    pub fn compare_to_int(&self, other: IntDirection) -> i32 {
        match self {
            Direction::Int(a) => a.compare_int(other),
            Direction::Big(a) => a.compare_big(&BigIntDirection::from_int(other)),
        }
    }

    pub fn compare_from(&self, p1: &Direction, p2: &Direction) -> i32 {
        if p1.compare_to(self) >= 0 {
            if p2.compare_to(self) >= 0 {
                p1.compare_to(p2)
            } else {
                -1
            }
        } else if p2.compare_to(self) >= 0 {
            1
        } else {
            p1.compare_to(p2)
        }
    }

    pub fn angle_approx(&self) -> f64 {
        self.vector().angle_approx()
    }

    pub fn name(&self) -> &'static str {
        let named = [
            (IntDirection::RIGHT, "RIGHT"),
            (IntDirection::RIGHT45, "UP-RIGHT"),
            (IntDirection::UP, "UP"),
            (IntDirection::UP45, "UP-LEFT"),
            (IntDirection::LEFT, "LEFT"),
            (IntDirection::LEFT45, "DOWN-LEFT"),
            (IntDirection::DOWN, "DOWN"),
            (IntDirection::DOWN45, "DOWN-RIGHT"),
            (IntDirection::NULL, "NULL"),
        ];

        named
            .iter()
            .find(|(d, _)| self.compare_to_int(*d) == 0)
            .map_or("UNKNOWN", |(_, name)| name)
    }
}
