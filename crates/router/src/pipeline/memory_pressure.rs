use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use sysinfo::System;

const FLOOR_BYTES: u64 = 4 << 30;
const RACER_BYTES: u64 = 2 << 30;
const RECHECK: Duration = Duration::from_millis(100);

struct Probe {
    system: Option<System>,
    checked: Option<(Instant, bool)>,
}

static PROBE: Mutex<Probe> = Mutex::new(Probe {
    system: None,
    checked: None,
});

pub fn memory_low() -> bool {
    let mut probe = PROBE.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();

    if let Some((at, low)) = probe.checked
        && now - at < RECHECK
    {
        return low;
    }

    if probe.system.is_none() {
        probe.system = System::new().ok();
    }

    let low = probe.system.as_mut().is_some_and(|system| {
        system.refresh_memory();

        system.available_memory() < FLOOR_BYTES.max(system.total_memory() / 3)
    });
    probe.checked = Some((now, low));

    low
}

pub fn racer_capacity() -> Option<usize> {
    let mut probe = PROBE.lock().unwrap_or_else(PoisonError::into_inner);

    if probe.system.is_none() {
        probe.system = System::new().ok();
    }

    probe.system.as_mut().map(|system| {
        system.refresh_memory();

        usize::try_from(system.available_memory() / RACER_BYTES).unwrap_or(usize::MAX)
    })
}
