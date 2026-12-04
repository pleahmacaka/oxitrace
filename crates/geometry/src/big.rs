// ported from: datastructures/BigIntAux.java

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, ToPrimitive, Zero};

use crate::basics::CRIT_INT;

pub(crate) fn big(value: impl Into<BigInt>) -> BigInt {
    value.into()
}

pub(crate) fn determinant(x1: &BigInt, y1: &BigInt, x2: &BigInt, y2: &BigInt) -> BigInt {
    x1 * y2 - x2 * y1
}

pub(crate) struct Rational {
    pub x: BigInt,
    pub y: BigInt,
    pub z: BigInt,
}

pub(crate) fn add_rational(
    ax: &BigInt,
    ay: &BigInt,
    az: &BigInt,
    bx: &BigInt,
    by: &BigInt,
    bz: &BigInt,
) -> Rational {
    if az == bz {
        return Rational {
            x: ax + bx,
            y: ay + by,
            z: az.clone(),
        };
    }

    Rational {
        x: ax * bz + bx * az,
        y: ay * bz + by * az,
        z: az * bz,
    }
}

pub(crate) fn binary_gcd(a: i32, b: i32) -> i32 {
    let mut a = a as u32;
    let mut b = b as u32;

    while b != 0 {
        (a, b) = (b, a % b);
    }

    a as i32
}

pub(crate) fn java_mod(value: &BigInt, modulus: &BigInt) -> BigInt {
    value.mod_floor(modulus)
}

pub(crate) fn divides(value: &BigInt, divisor: &BigInt) -> bool {
    !divisor.is_zero() && java_mod(value, divisor).is_zero()
}

pub(crate) fn floor_divide(numerator: &BigInt, denominator: &BigInt) -> BigInt {
    let (numerator, denominator) = if denominator.is_negative() {
        (-numerator, -denominator)
    } else {
        (numerator.clone(), denominator.clone())
    };

    let (quotient, remainder) = numerator.div_rem(&denominator);

    if remainder.is_negative() {
        quotient - 1
    } else {
        quotient
    }
}

pub(crate) fn within_crit(value: &BigInt) -> bool {
    value.abs() <= big(CRIT_INT)
}

pub(crate) fn int_value(value: &BigInt) -> i32 {
    let low = value.iter_u32_digits().next().unwrap_or(0);

    if value.is_negative() {
        (low as i32).wrapping_neg()
    } else {
        low as i32
    }
}

pub(crate) fn double_value(value: &BigInt) -> f64 {
    value.to_f64().unwrap_or(f64::NAN)
}

pub(crate) fn sign(value: &BigInt) -> i32 {
    if value.is_positive() {
        1
    } else if value.is_negative() {
        -1
    } else {
        0
    }
}

pub(crate) fn one() -> BigInt {
    BigInt::one()
}
