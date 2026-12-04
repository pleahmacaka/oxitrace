// ported from: autoroute/pipeline/RipupMemory.java

use std::collections::{BTreeMap, BTreeSet};

pub const MAX_FAILURES_WHILE_KEPT_AWAY: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    None,
    Resolved,
    Flipped,
    Retired,
}

#[derive(Clone, Debug)]
struct Entry {
    flipped: bool,
    failures_while_kept_away: i32,
    last_failure_pass: i32,
}

impl Entry {
    fn new(flipped: bool) -> Entry {
        Entry {
            flipped,
            failures_while_kept_away: 0,
            last_failure_pass: -1,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RipupMemory {
    active: BTreeMap<i32, BTreeMap<i32, Entry>>,
    seen: BTreeMap<i32, BTreeMap<i32, i32>>,
    flipped_pairs: BTreeSet<(i32, i32)>,
    retired_pairs: BTreeSet<(i32, i32)>,
}

fn pair_key(a: i32, b: i32) -> (i32, i32) {
    (a.min(b), a.max(b))
}

impl RipupMemory {
    pub fn record_ripup_of_nets(
        &mut self,
        ripper_net: i32,
        ripped_nets: &BTreeSet<i32>,
        pass: i32,
    ) -> BTreeSet<i32> {
        let mut started = BTreeSet::new();

        for &ripped_net in ripped_nets {
            if ripped_net == ripper_net || ripped_net <= 0 {
                continue;
            }

            let pair = pair_key(ripper_net, ripped_net);

            if self.retired_pairs.contains(&pair) || self.flipped_pairs.contains(&pair) {
                continue;
            }

            let previous_pass = self
                .seen
                .entry(ripper_net)
                .or_default()
                .insert(ripped_net, pass);
            let exists = self
                .active
                .get(&ripped_net)
                .is_some_and(|by_kept_from| by_kept_from.contains_key(&ripper_net));

            if !exists {
                if previous_pass.is_none_or(|p| p == pass) {
                    continue;
                }

                self.active
                    .entry(ripped_net)
                    .or_default()
                    .insert(ripper_net, Entry::new(false));
                started.insert(ripped_net);
            }
        }

        started
    }

    pub fn nets_not_to_rip(&self, net: i32) -> BTreeSet<i32> {
        self.active
            .get(&net)
            .map(|by_kept_from| by_kept_from.keys().copied().collect())
            .unwrap_or_default()
    }

    pub fn is_kept_away(&self, net: i32) -> bool {
        self.active.get(&net).is_some_and(|m| !m.is_empty())
    }

    pub fn record_outcome(
        &mut self,
        net: i32,
        kept_from_net: i32,
        routed: bool,
        pass: i32,
    ) -> Outcome {
        let Some(entry) = self
            .active
            .get_mut(&net)
            .and_then(|by_kept_from| by_kept_from.get_mut(&kept_from_net))
        else {
            return Outcome::None;
        };

        if routed {
            self.remove(net, kept_from_net);

            return Outcome::Resolved;
        }

        if entry.last_failure_pass == pass {
            return Outcome::None;
        }

        entry.last_failure_pass = pass;
        entry.failures_while_kept_away += 1;

        if entry.failures_while_kept_away < MAX_FAILURES_WHILE_KEPT_AWAY {
            return Outcome::None;
        }

        let flipped = entry.flipped;
        self.remove(net, kept_from_net);
        let pair = pair_key(net, kept_from_net);

        if flipped {
            self.retired_pairs.insert(pair);

            return Outcome::Retired;
        }

        self.flipped_pairs.insert(pair);
        self.active
            .entry(kept_from_net)
            .or_default()
            .insert(net, Entry::new(true));

        Outcome::Flipped
    }

    pub fn active_count(&self) -> usize {
        self.active.values().map(BTreeMap::len).sum()
    }

    fn remove(&mut self, kept_away_net: i32, kept_from_net: i32) {
        let Some(by_kept_from) = self.active.get_mut(&kept_away_net) else {
            return;
        };

        by_kept_from.remove(&kept_from_net);

        if by_kept_from.is_empty() {
            self.active.remove(&kept_away_net);
        }
    }
}
