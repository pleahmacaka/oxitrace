pub(crate) fn round(value: f64) -> i64 {
    if value.is_nan() {
        return 0;
    }

    let floor = value.floor();
    let rounded = if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    };

    rounded as i64
}

pub(crate) fn round_i32(value: f64) -> i32 {
    round(value) as i32
}

pub(crate) fn floor_i32(value: f64) -> i32 {
    value.floor() as i32
}

pub(crate) fn ceil_i32(value: f64) -> i32 {
    value.ceil() as i32
}

pub(crate) fn rint(value: f64) -> f64 {
    value.round_ties_even()
}

pub(crate) fn abs_i32(value: i32) -> i32 {
    value.wrapping_abs()
}

pub(crate) fn float_max_value() -> f64 {
    f64::from(f32::MAX)
}

pub(crate) struct JavaRandom {
    seed: i64,
}

impl JavaRandom {
    const MULTIPLIER: i64 = 0x5_DEEC_E66D;

    const MASK: i64 = (1 << 48) - 1;

    pub(crate) fn new(seed: i64) -> JavaRandom {
        JavaRandom {
            seed: (seed ^ Self::MULTIPLIER) & Self::MASK,
        }
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(Self::MULTIPLIER).wrapping_add(0xB) & Self::MASK;

        (self.seed >> (48 - bits)) as i32
    }

    pub(crate) fn next_int(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "bound must be positive");

        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next(31))) >> 31) as i32;
        }

        loop {
            let bits = self.next(31);
            let value = bits % bound;

            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }
}

pub(crate) fn sort<T: Copy>(a: &mut [T], compare: impl Fn(&T, &T) -> i32) {
    const MIN_MERGE: usize = 32;

    let n = a.len();

    if n < 2 {
        return;
    }

    if n >= MIN_MERGE {
        // Java's TimSort and this stable sort agree only while the comparator is consistent
        a.sort_by(|x, y| compare(x, y).cmp(&0));

        return;
    }

    let mut run = 2;

    if compare(&a[1], &a[0]) < 0 {
        while run < n && compare(&a[run], &a[run - 1]) < 0 {
            run += 1;
        }

        a[..run].reverse();
    } else {
        while run < n && compare(&a[run], &a[run - 1]) >= 0 {
            run += 1;
        }
    }

    for start in run..n {
        let pivot = a[start];
        let mut left = 0;
        let mut right = start;

        while left < right {
            let mid = (left + right) / 2;

            if compare(&pivot, &a[mid]) < 0 {
                right = mid;
            } else {
                left = mid + 1;
            }
        }

        a.copy_within(left..start, left + 1);
        a[left] = pivot;
    }
}
