use num_bigint::BigInt;

pub(crate) struct Decimal {
    pub negative: bool,
    pub digits: String,
    pub exponent: i32,
}

// shortest digits; differs from Java only for subnormals, where Java keeps two digits
pub(crate) fn decimal(value: f64) -> Decimal {
    let negative = value.is_sign_negative();
    let magnitude = value.abs();

    if magnitude == 0.0 {
        return Decimal {
            negative,
            digits: "0".to_string(),
            exponent: 0,
        };
    }

    let formatted = format!("{magnitude:e}");
    let (mantissa, exponent) = formatted
        .split_once('e')
        .expect("exponent format always has an exponent");

    Decimal {
        negative,
        digits: mantissa.replace('.', ""),
        exponent: exponent.parse().expect("exponent is an integer"),
    }
}

pub(crate) fn to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }

    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }

    let d = decimal(value);
    let sign = if d.negative { "-" } else { "" };
    let digits = d.digits.as_str();
    let e = d.exponent;

    if (-3..7).contains(&e) {
        let (int_part, frac_part) = if e >= 0 {
            let int_len = (e + 1) as usize;

            if digits.len() <= int_len {
                (
                    format!("{digits}{}", "0".repeat(int_len - digits.len())),
                    "0".to_string(),
                )
            } else {
                (digits[..int_len].to_string(), digits[int_len..].to_string())
            }
        } else {
            (
                "0".to_string(),
                format!("{}{digits}", "0".repeat((-e - 1) as usize)),
            )
        };

        return format!("{sign}{int_part}.{frac_part}");
    }

    let tail = if digits.len() > 1 { &digits[1..] } else { "0" };

    format!("{sign}{}.{tail}E{e}", &digits[..1])
}

pub(crate) fn float_to_string(value: f32) -> String {
    to_string(value.to_string().parse().unwrap_or(f64::from(value)))
}

pub(crate) fn plain_stripped(value: f64) -> String {
    let d = decimal(value);

    if d.digits == "0" {
        return "0".to_string();
    }

    let sign = if d.negative { "-" } else { "" };
    let digits = d.digits.as_str();
    let point = d.exponent + 1;

    let body = if point >= digits.len() as i32 {
        format!("{digits}{}", "0".repeat(point as usize - digits.len()))
    } else if point > 0 {
        format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    } else {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    };

    format!("{sign}{body}")
}

pub(crate) fn exact(value: f64) -> (BigInt, BigInt) {
    let d = decimal(value);
    let mut numerator: BigInt = d.digits.parse().expect("decimal digits");

    if d.negative {
        numerator = -numerator;
    }

    let power = d.exponent - (d.digits.len() as i32 - 1);
    let ten = BigInt::from(10);

    if power >= 0 {
        (numerator * ten.pow(power as u32), BigInt::from(1))
    } else {
        (numerator, ten.pow((-power) as u32))
    }
}
