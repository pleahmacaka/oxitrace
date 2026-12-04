// ported from: io/specctra/SesNumbers.java

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, ToPrimitive, Zero};
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::structure::Unit;

use crate::java_double;
use crate::ses_writer::SesError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fraction {
    numerator: BigInt,
    denominator: BigInt,
}

impl Fraction {
    pub fn new(numerator: BigInt, denominator: BigInt) -> Fraction {
        let gcd = numerator.gcd(&denominator);
        let sign = if denominator.is_negative() {
            -BigInt::one()
        } else {
            BigInt::one()
        };

        if gcd.is_zero() {
            return Fraction {
                numerator,
                denominator,
            };
        }

        Fraction {
            numerator: numerator / &gcd * &sign,
            denominator: denominator / &gcd * &sign,
        }
    }

    pub fn from_int(value: i64) -> Fraction {
        Fraction::new(BigInt::from(value), BigInt::one())
    }

    pub fn add(&self, other: &Fraction) -> Fraction {
        Fraction::new(
            &self.numerator * &other.denominator + &other.numerator * &self.denominator,
            &self.denominator * &other.denominator,
        )
    }

    pub fn multiply(&self, other: &Fraction) -> Fraction {
        Fraction::new(
            &self.numerator * &other.numerator,
            &self.denominator * &other.denominator,
        )
    }

    pub fn divide(&self, other: &Fraction) -> Fraction {
        Fraction::new(
            &self.numerator * &other.denominator,
            &self.denominator * &other.numerator,
        )
    }

    pub fn is_positive(&self) -> bool {
        self.numerator.is_positive()
    }

    pub fn to_f64(&self) -> f64 {
        if self.numerator.is_zero() {
            return 0.0;
        }

        let magnitude = self.numerator.abs();
        let shift = 66 - (magnitude.bits() as i64 - self.denominator.bits() as i64);
        let (quotient, remainder) = if shift >= 0 {
            (magnitude << shift as u64).div_rem(&self.denominator)
        } else {
            magnitude.div_rem(&(&self.denominator << (-shift) as u64))
        };
        let sticky = u128::from(!remainder.is_zero());
        let bits = (quotient.to_u128().expect("quotient fits 68 bits") << 1) | sticky;
        let value = bits as f64 * 2f64.powi(-(shift as i32) - 1);

        if self.numerator.is_negative() {
            -value
        } else {
            value
        }
    }
}

fn micrometers(unit: Unit) -> Fraction {
    match unit {
        Unit::Um => Fraction::from_int(1),
        Unit::Mm => Fraction::from_int(1000),
        Unit::Mil => Fraction::new(BigInt::from(254), BigInt::from(10)),
        Unit::Inch => Fraction::from_int(25400),
    }
}

pub fn session_scale(
    board: &BasicBoard,
    unit: Unit,
    resolution: i32,
) -> Result<Fraction, SesError> {
    let communication = &board.communication;
    let base = match communication.dsn_scale_factor {
        Some(scale_factor) => from_double(scale_factor)?,
        None => Fraction::from_int(i64::from(communication.resolution)),
    };

    Ok(base
        .multiply(&micrometers(unit))
        .divide(&micrometers(communication.unit))
        .divide(&Fraction::from_int(i64::from(resolution))))
}

pub fn from_double(value: f64) -> Result<Fraction, SesError> {
    if !value.is_finite() {
        return Err(SesError("Non-finite SES number".to_string()));
    }

    let (numerator, denominator) = java_double::exact(value);

    Ok(Fraction::new(numerator, denominator))
}

pub fn format(value: &Fraction) -> String {
    if value.denominator.is_one() {
        return value.numerator.to_string();
    }

    let scale = 24.max(2 * value.denominator.to_string().len() + 8);
    let scaled = value.numerator.abs() * BigInt::from(10).pow(scale as u32);
    let (mut quotient, remainder) = scaled.div_rem(&value.denominator);
    let twice = remainder * 2;

    if twice > value.denominator || (twice == value.denominator && quotient.is_odd()) {
        quotient += 1;
    }

    let digits = format!("{quotient:0>width$}", width = scale + 1);
    let (int_part, frac_part) = digits.split_at(digits.len() - scale);
    let sign = if value.numerator.is_negative() && !quotient.is_zero() {
        "-"
    } else {
        ""
    };

    format!("{sign}{int_part}.{frac_part}")
}
