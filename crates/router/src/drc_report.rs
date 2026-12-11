// ported from: drc/DesignRulesChecker.java, io/kicad/KiCadDrcReport.java, io/kicad/KiCadDrcViolation.java

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jiff::ZonedDateTime;
use oxitrace_board::drc::{ClearanceViolation, all_clearance_violations};
use oxitrace_board::facade::{BasicBoard, java_hash_map_order};
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::structure::Unit;
use oxitrace_board::zone_islands::{IslandKind, ZoneIslandViolation, zone_island_violations};
use oxitrace_geometry::{FloatPoint, PolylineShapeOps, TileShape};
use serde_json::{Value, json};

use crate::board_statistics::{BoardStatistics, bounds, trace_length};

const TRACK_DANGLING: &str = "track_dangling";
const VIA_DANGLING: &str = "via_dangling";

struct UnconnectedItems {
    first: Arc<Item>,
    second: Option<Arc<Item>>,
    all: Vec<Arc<Item>>,
    kind: &'static str,
}

impl UnconnectedItems {
    fn dangling(item: &Arc<Item>, kind: &'static str) -> UnconnectedItems {
        UnconnectedItems {
            first: Arc::clone(item),
            second: None,
            all: vec![Arc::clone(item)],
            kind,
        }
    }

    fn is_dangling(&self) -> bool {
        self.kind == TRACK_DANGLING || self.kind == VIA_DANGLING
    }
}

pub fn kicad_drc_report(
    board: &BasicBoard,
    source_file: &str,
    coordinate_unit: &str,
    version: &str,
) -> Value {
    let report = Report {
        board,
        unit: coordinate_unit,
    };
    let mut violations = Vec::new();
    let mut unconnected = Vec::new();

    for violation in all_clearance_violations(board) {
        violations.push(report.clearance(&violation));
    }

    for items in unconnected_items(board) {
        let entry = report.unconnected(&items);

        if items.is_dangling() {
            violations.push(entry);
        } else {
            unconnected.push(entry);
        }
    }

    for island in zone_island_violations(board) {
        let entry = report.zone_island(&island);

        match island.kind {
            IslandKind::Unconnected => unconnected.push(entry),
            IslandKind::DeadCopper => violations.push(entry),
        }
    }

    let optimizer_score = BoardStatistics::without_checks(board, bounds(board)).optimizer_score();

    json!({
        "$schema": "https://schemas.kicad.org/drc.v1.json",
        "coordinateUnits": coordinate_unit,
        "date": iso_offset_date_time(&ZonedDateTime::now()),
        "kicadVersion": "N/A",
        "freeroutingVersion": version,
        "source": source_file,
        "unconnectedItems": unconnected,
        "violations": violations,
        "schematicParity": [],
        "optimizerScore": two_decimals(f64::from(optimizer_score)),
    })
}

fn unconnected_items(board: &BasicBoard) -> Vec<UnconnectedItems> {
    let mut by_net: HashMap<i32, Vec<Arc<Item>>> = HashMap::new();
    let mut net_order = Vec::new();

    for item in board.items().filter(|i| i.is_connectable()) {
        let Some(&net) = item.net_numbers.first() else {
            continue;
        };

        by_net
            .entry(net)
            .or_insert_with(|| {
                net_order.push(net);
                Vec::new()
            })
            .push(Arc::clone(item));
    }

    let mut result = Vec::new();

    for net in java_hash_map_order(&net_order) {
        let net_items = &by_net[&net];

        if net_items.len() <= 1 {
            continue;
        }

        let members: HashSet<i32> = net_items.iter().map(|i| i.id).collect();
        let mut processed = HashSet::new();
        let mut sets: Vec<Vec<Arc<Item>>> = Vec::new();

        for item in net_items {
            if processed.contains(&item.id) {
                continue;
            }

            let set: Vec<Arc<Item>> = item
                .connected_set(board, net)
                .into_values()
                .filter(|i| members.contains(&i.id))
                .collect();

            if !set.is_empty() {
                processed.extend(set.iter().map(|i| i.id));
                sets.push(set);
            }
        }

        if let [first, second, ..] = sets.as_slice() {
            result.push(UnconnectedItems {
                first: representative(first),
                second: Some(representative(second)),
                all: first.iter().chain(second).cloned().collect(),
                kind: "unconnectedItems",
            });
        }
    }

    for item in board.items().filter(|i| i.trace().is_some()) {
        let dangling = item.trace_start_contacts(board).is_empty()
            || item.trace_end_contacts(board).is_empty();

        if dangling && !result.iter().any(|u| u.first.id == item.id) {
            result.push(UnconnectedItems::dangling(item, TRACK_DANGLING));
        }
    }

    for item in board.items().filter(|i| i.is_via() && i.is_tail(board)) {
        result.push(UnconnectedItems::dangling(item, VIA_DANGLING));
    }

    result
}

fn representative(set: &[Arc<Item>]) -> Arc<Item> {
    let item = set
        .iter()
        .find(|i| i.is_pin())
        .or_else(|| set.iter().find(|i| i.trace().is_some()))
        .unwrap_or(&set[0]);

    Arc::clone(item)
}

struct Report<'a> {
    board: &'a BasicBoard,
    unit: &'a str,
}

impl Report<'_> {
    fn clearance(&self, violation: &ClearanceViolation) -> Value {
        let first = self.description(&violation.first_item);
        let second = self.description(&violation.second_item);
        let items = vec![
            self.item_entry(&violation.first_item, first.clone()),
            self.item_entry(&violation.second_item, second.clone()),
        ];
        let (kind, text) = if violation.hole_to_hole {
            ("hole_to_hole", "Drilled holes too close together:")
        } else if is_hole(&violation.first_item) || is_hole(&violation.second_item) {
            ("holeClearance", "Hole clearance violation between")
        } else {
            ("clearance", "Clearance violation between")
        };
        let description = format!(
            "{text} {first} and {second} (expected: {} {unit}, actual: {} {unit})",
            java_fixed(self.convert(violation.expected_clearance), 4),
            java_fixed(self.convert(violation.actual_clearance), 4),
            unit = self.unit,
        );

        violation_entry(kind, description, "error", items)
    }

    fn unconnected(&self, unconnected: &UnconnectedItems) -> Value {
        if unconnected.is_dangling() {
            let item = &unconnected.first;
            let (item_description, description) = if unconnected.kind == VIA_DANGLING {
                (
                    self.description(item),
                    "Via is not connected or connected on only one layer",
                )
            } else {
                (self.track_description(item), "Track has unconnected end")
            };
            let items = vec![self.item_entry(item, item_description)];

            return violation_entry(unconnected.kind, description.to_string(), "warning", items);
        }

        let items = unconnected
            .all
            .iter()
            .map(|i| self.item_entry(i, self.description(i)))
            .collect();
        let from = self.description(&unconnected.first);
        let description = match &unconnected.second {
            Some(second) => format!(
                "Unconnected items: {from} and {} ({} total items in net)",
                self.description(second),
                unconnected.all.len()
            ),
            None => format!("Unconnected item: {from}"),
        };

        violation_entry(unconnected.kind, description, "warning", items)
    }

    fn zone_island(&self, island: &ZoneIslandViolation) -> Value {
        let area = self.board.item(island.area_id);
        let mut items = Vec::new();

        if let Some(area) = area {
            let [x, y] = island.location;
            items.push(self.entry(self.description(area), FloatPoint::new(x, y), area.id));
        }

        items.extend(
            island
                .items
                .iter()
                .filter_map(|&id| self.board.item(id))
                .map(|i| self.item_entry(i, self.description(i))),
        );

        let net_name = (island.net > 0)
            .then(|| self.board.rules.nets.get(island.net))
            .flatten()
            .map_or("unknown", |n| n.name.as_str());
        let (kind, severity, description) = match island.kind {
            IslandKind::DeadCopper => (
                "isolated_island_dead_copper",
                "warning",
                format!(
                    "Isolated copper island without electrical connection on net [{net_name}] (Conduction Area #{})",
                    island.area_id
                ),
            ),
            IslandKind::Unconnected => (
                "isolated_island_unconnected",
                "error",
                format!(
                    "Isolated copper island on net [{net_name}] containing {} disconnected item(s) from Conduction Area #{}",
                    island.items.len(),
                    island.area_id
                ),
            ),
        };

        violation_entry(kind, description, severity, items)
    }

    fn item_entry(&self, item: &Item, description: String) -> Value {
        let centre = TileShape::Box(item.bounding_box(self.board)).centre_of_gravity();

        self.entry(description, centre, item.id)
    }

    fn entry(&self, description: String, position: FloatPoint, id: i32) -> Value {
        json!({
            "description": description,
            "pos": {
                "x": two_decimals(self.convert(position.x)),
                "y": two_decimals(self.convert(position.y)),
            },
            "uuid": id.to_string(),
        })
    }

    fn description(&self, item: &Item) -> String {
        let kind = match &item.kind {
            ItemKind::PolylineTrace(_) => "Trace",
            ItemKind::Via(_) => "Via",
            ItemKind::Pin(_) => "Pin",
            ItemKind::ConductionArea(_) => "Conduction Area",
            _ => item.class_name(),
        };

        format!("{kind}{}", self.net_suffix(item))
    }

    fn track_description(&self, item: &Item) -> String {
        let mut description = format!("Track{}", self.net_suffix(item));

        if let Some(trace) = item.trace() {
            let layer = usize::try_from(trace.layer)
                .ok()
                .and_then(|l| self.board.layer_structure.layers.get(l))
                .map_or("", |l| l.name.as_str());
            let length = java_fixed(self.convert(trace_length(item)), 4);

            description.push_str(&format!(" on {layer}, length {length} {}", self.unit));
        }

        description
    }

    fn net_suffix(&self, item: &Item) -> String {
        item.net_numbers
            .first()
            .and_then(|&n| self.board.rules.nets.get(n))
            .map(|net| format!(" [{}]", net.name))
            .unwrap_or_default()
    }

    fn convert(&self, board_value: f64) -> f64 {
        let communication = &self.board.communication;
        let dsn_value = board_value / communication.dsn_scale_factor.unwrap_or(1.0);
        let target = match self.unit {
            "mm" => Unit::Mm,
            "mil" => Unit::Mil,
            "inch" => Unit::Inch,
            "um" => Unit::Um,
            _ => communication.unit,
        };

        if target == communication.unit {
            return dsn_value;
        }

        Unit::scale(dsn_value, communication.unit, target)
    }
}

fn violation_entry(kind: &str, description: String, severity: &str, items: Vec<Value>) -> Value {
    json!({
        "description": description,
        "items": items,
        "severity": severity,
        "type": kind,
    })
}

fn is_hole(item: &Item) -> bool {
    item.is_via() || item.is_pin()
}

fn iso_offset_date_time(now: &ZonedDateTime) -> String {
    let local = now.strftime("%Y-%m-%dT%H:%M:%S%.f");

    if now.offset().is_zero() {
        return format!("{local}Z");
    }

    format!("{local}{}", now.strftime("%:z"))
}

fn two_decimals(value: f64) -> Value {
    if !value.is_finite() {
        return Value::Null;
    }

    let rounded: f64 = java_fixed(value, 2).parse().unwrap_or(value);

    Value::from(rounded + 0.0)
}

fn java_fixed(value: f64, decimals: usize) -> String {
    let plain = value.abs().to_string();
    let (whole, fraction) = plain.split_once('.').unwrap_or((&plain, ""));
    let mut digits: Vec<u8> = whole
        .bytes()
        .chain(
            fraction
                .bytes()
                .chain(std::iter::repeat(b'0'))
                .take(decimals),
        )
        .collect();

    if fraction
        .as_bytes()
        .get(decimals)
        .is_some_and(|&d| d >= b'5')
    {
        round_up(&mut digits);
    }

    let split = digits.len() - decimals;
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let whole = String::from_utf8_lossy(&digits[..split]);
    let fraction = String::from_utf8_lossy(&digits[split..]);

    format!("{sign}{whole}.{fraction}")
}

fn round_up(digits: &mut Vec<u8>) {
    for digit in digits.iter_mut().rev() {
        if *digit == b'9' {
            *digit = b'0';
        } else {
            *digit += 1;
            return;
        }
    }

    digits.insert(0, b'1');
}
