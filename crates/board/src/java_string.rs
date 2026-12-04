use std::cmp::Ordering;

fn fold(unit: u16) -> u16 {
    let upper = char::from_u32(u32::from(unit))
        .map(|c| {
            let mut upper = c.to_uppercase();

            match (upper.next(), upper.next()) {
                (Some(u), None) if (u as u32) <= 0xFFFF => u,
                _ => c,
            }
        })
        .map_or(unit, |c| c as u16);

    char::from_u32(u32::from(upper))
        .map(|c| {
            let mut lower = c.to_lowercase();

            match (lower.next(), lower.next()) {
                (Some(l), None) if (l as u32) <= 0xFFFF => l as u16,
                _ => upper,
            }
        })
        .unwrap_or(upper)
}

pub fn compare_ignore_case(a: &str, b: &str) -> Ordering {
    let mut left = a.encode_utf16();
    let mut right = b.encode_utf16();

    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => match fold(x).cmp(&fold(y)) {
                Ordering::Equal => {}
                other => return other,
            },
        }
    }
}

pub fn equals_ignore_case(a: &str, b: &str) -> bool {
    compare_ignore_case(a, b) == Ordering::Equal
}

pub fn compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

#[derive(Clone, Debug)]
pub struct IgnoreCaseName(pub String);

impl PartialEq for IgnoreCaseName {
    fn eq(&self, other: &IgnoreCaseName) -> bool {
        equals_ignore_case(&self.0, &other.0)
    }
}

impl Eq for IgnoreCaseName {}

impl PartialOrd for IgnoreCaseName {
    fn partial_cmp(&self, other: &IgnoreCaseName) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for IgnoreCaseName {
    fn cmp(&self, other: &IgnoreCaseName) -> Ordering {
        compare_ignore_case(&self.0, &other.0)
    }
}
