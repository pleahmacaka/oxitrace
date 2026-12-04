// Java's %.Nf rounds the shortest decimal form half-up, not the exact binary value
pub(crate) fn fixed(value: f64, decimals: usize) -> String {
    if !value.is_finite() {
        return format!("{value}");
    }

    let text = format!("{}", value.abs());
    let (int_part, frac_part) = text.split_once('.').unwrap_or((&text, ""));
    let frac = frac_part.as_bytes();
    let mut digits: Vec<u8> = int_part.bytes().collect();

    for i in 0..decimals {
        digits.push(frac.get(i).copied().unwrap_or(b'0'));
    }

    if frac.get(decimals).is_some_and(|d| *d >= b'5') {
        let mut i = digits.len();

        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }

            i -= 1;

            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
    }

    let split = digits.len() - decimals;
    let mut result = String::new();

    if value.is_sign_negative() {
        result.push('-');
    }

    result.push_str(std::str::from_utf8(&digits[..split]).unwrap_or("0"));

    if decimals > 0 {
        result.push('.');
        result.push_str(std::str::from_utf8(&digits[split..]).unwrap_or("0"));
    }

    result
}

pub(crate) fn two_decimals(value: f64) -> f64 {
    let rounded: f64 = fixed(value, 2).parse().unwrap_or(value);

    if rounded == 0.0 { 0.0 } else { rounded }
}
