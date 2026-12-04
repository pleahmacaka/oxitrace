// ported from: rules/BoardRules.java

use std::collections::{BTreeMap, BTreeSet};

use super::clearance_matrix::ClearanceMatrix;
use super::default_item_clearance_classes::{DefaultItemClearanceClasses, ItemClass};
use super::differential_pairs::DifferentialPairs;
use super::meander_pattern_type::MeanderPatternType;
use super::net::Net;
use super::net_classes::NetClasses;
use super::net_meander_constraint::NetMeanderConstraint;
use super::nets::Nets;
use super::pin_clearance_source::PinClearanceSource;
use super::via_infos::ViaInfos;
use super::via_rule::ViaRule;
use crate::library::Padstacks;
use crate::registry::Registry;
use crate::structure::{AngleRestriction, LayerStructure};

#[derive(Clone, Debug)]
pub struct BoardRules {
    pub clearance_matrix: ClearanceMatrix,
    pub nets: Nets,
    pub via_infos: ViaInfos,
    pub via_rules: Registry<ViaRule>,
    pub net_classes: NetClasses,
    pub differential_pairs: DifferentialPairs,
    layer_structure: LayerStructure,
    trace_angle_restriction: AngleRestriction,
    ignore_conduction: bool,
    min_trace_half_width: i32,
    max_trace_half_width: i32,
    pin_edge_to_turn_dist: f64,
    use_slow_autoroute_algorithm: bool,
    hole_clearance: i32,
    min_hole_to_hole: i32,
    exact_copper: bool,
    via_in_pad: bool,
    via_touching_pad: bool,
    pub clearance_tolerance_um: f64,
    pub pin_clearance_sources: Option<BTreeMap<i32, PinClearanceSource>>,
    min_allowed_trace_half_width: i32,
    default_meander_constraints: BTreeMap<MeanderPatternType, NetMeanderConstraint>,
    explicit_meander_constraints: BTreeSet<MeanderPatternType>,
}

impl BoardRules {
    pub fn new(layer_structure: LayerStructure, clearance_matrix: ClearanceMatrix) -> BoardRules {
        let mut rules = BoardRules {
            clearance_matrix,
            nets: Nets::new(),
            via_infos: ViaInfos::default(),
            via_rules: Registry::default(),
            net_classes: NetClasses::default(),
            differential_pairs: DifferentialPairs::default(),
            layer_structure,
            trace_angle_restriction: AngleRestriction::FortyfiveDegree,
            ignore_conduction: true,
            min_trace_half_width: 100_000,
            max_trace_half_width: 100,
            pin_edge_to_turn_dist: 0.0,
            use_slow_autoroute_algorithm: false,
            hole_clearance: 0,
            min_hole_to_hole: 0,
            exact_copper: true,
            via_in_pad: false,
            via_touching_pad: false,
            clearance_tolerance_um: 1.0,
            pin_clearance_sources: None,
            min_allowed_trace_half_width: 0,
            default_meander_constraints: BTreeMap::new(),
            explicit_meander_constraints: BTreeSet::new(),
        };
        rules.init_default_meander_constraints(1000.0);

        rules
    }

    pub fn layer_structure(&self) -> &LayerStructure {
        &self.layer_structure
    }

    pub fn init_default_meander_constraints(&mut self, mm_to_board_scale: f64) {
        for pattern in MeanderPatternType::VALUES {
            if !self.explicit_meander_constraints.contains(&pattern) {
                self.default_meander_constraints.insert(
                    pattern,
                    NetMeanderConstraint::create_default_preset(pattern, mm_to_board_scale),
                );
            }
        }
    }

    pub fn has_explicit_meander_constraint(&self, pattern: MeanderPatternType) -> bool {
        self.explicit_meander_constraints.contains(&pattern)
    }

    pub fn default_meander_constraint(
        &self,
        pattern: Option<MeanderPatternType>,
    ) -> NetMeanderConstraint {
        let key = pattern.unwrap_or(MeanderPatternType::SingleTrack);

        self.default_meander_constraints
            .get(&key)
            .copied()
            .unwrap_or_else(|| NetMeanderConstraint::create_default_preset(key, 1000.0))
    }

    pub fn set_default_meander_constraint(
        &mut self,
        pattern: MeanderPatternType,
        constraint: NetMeanderConstraint,
    ) {
        self.default_meander_constraints.insert(pattern, constraint);
        self.explicit_meander_constraints.insert(pattern);
    }

    pub fn meander_constraint_with_fallback(
        &self,
        net: Option<&Net>,
        fallback: Option<MeanderPatternType>,
    ) -> NetMeanderConstraint {
        if let Some(net) = net {
            if let Some(c) = net.explicit_meander_constraint()
                && net.has_explicit_meander_constraint()
            {
                return c;
            }

            let class = self.net_classes.get(net.net_class());

            if class.has_meander_constraint() {
                return class.meander_constraint();
            }
        }

        self.default_meander_constraint(fallback)
    }

    pub fn meander_constraint_for(&self, net: Option<&Net>) -> NetMeanderConstraint {
        let pattern = match net {
            Some(n) if self.differential_pairs.find_for_net(n.net_number).is_some() => {
                MeanderPatternType::DiffPair
            }
            _ => MeanderPatternType::SingleTrack,
        };

        self.meander_constraint_with_fallback(net, Some(pattern))
    }

    pub const fn default_clearance_class() -> i32 {
        1
    }

    pub const fn clearance_class_none() -> i32 {
        0
    }

    pub fn trace_half_width(&self, net_number: i32, layer: i32) -> i32 {
        let net = self.nets.get(net_number).expect("net exists");

        self.net_classes
            .get(net.net_class())
            .trace_half_width(layer)
            .max(self.min_allowed_trace_half_width)
    }

    pub fn trace_widths_are_layer_dependent(&self, net_number: i32) -> bool {
        let compare = self.trace_half_width(net_number, 0);

        (1..self.layer_structure.layers.len() as i32)
            .any(|i| self.trace_half_width(net_number, i) != compare)
    }

    pub fn min_trace_half_width(&self) -> i32 {
        self.min_trace_half_width
    }

    pub fn min_net_class_trace_half_width(&self) -> i32 {
        let mut result = self.min_trace_half_width;

        for (_, class) in self.net_classes.iter() {
            for layer in 0..class.layer_count() as i32 {
                let half_width = class.trace_half_width(layer);

                if half_width > 0 && class.is_active_routing_layer(layer) {
                    result = result.min(half_width);
                }
            }
        }

        result
    }

    pub fn min_allowed_trace_half_width(&self) -> i32 {
        self.min_allowed_trace_half_width
    }

    pub fn set_min_allowed_trace_half_width(&mut self, value: i32) {
        self.min_allowed_trace_half_width = value.max(0);
    }

    pub fn max_trace_half_width(&self) -> i32 {
        self.max_trace_half_width
    }

    pub fn hole_clearance(&self) -> i32 {
        self.hole_clearance
    }

    pub fn set_hole_clearance(&mut self, value: i32) {
        self.hole_clearance = value.max(0);
    }

    pub fn min_hole_to_hole(&self) -> i32 {
        self.min_hole_to_hole
    }

    pub fn set_min_hole_to_hole(&mut self, value: i32) {
        self.min_hole_to_hole = value.max(0);
    }

    pub fn is_exact_copper(&self) -> bool {
        self.exact_copper
    }

    pub fn set_exact_copper(&mut self, value: bool) {
        self.exact_copper = value;
    }

    pub fn is_via_in_pad(&self) -> bool {
        self.via_in_pad
    }

    pub fn is_via_touching_pad(&self) -> bool {
        self.via_touching_pad
    }

    pub fn set_via_in_pad(&mut self, via_in_pad: bool, via_touching_pad: bool) {
        self.via_in_pad = via_in_pad;
        self.via_touching_pad = via_touching_pad;
    }

    pub fn set_default_trace_half_width(&mut self, layer: usize, value: i32) {
        let class = self.default_net_class();
        self.net_classes
            .get_mut(class)
            .set_trace_half_width_on_layer(layer, value);
        self.min_trace_half_width = self.min_trace_half_width.min(value);
        self.max_trace_half_width = self.max_trace_half_width.max(value);
    }

    pub fn default_trace_half_width(&mut self, layer: i32) -> i32 {
        let class = self.default_net_class();

        self.net_classes.get(class).trace_half_width(layer)
    }

    pub fn set_default_trace_half_widths(&mut self, value: i32) {
        if value <= 0 {
            return;
        }

        let class = self.default_net_class();
        self.net_classes.get_mut(class).set_trace_half_width(value);
        self.min_trace_half_width = self.min_trace_half_width.min(value);
        self.max_trace_half_width = self.max_trace_half_width.max(value);
    }

    pub fn default_net_class(&mut self) -> usize {
        if self.net_classes.count() == 0 {
            self.create_default_net_class();
        }

        self.net_classes.id_at(0)
    }

    pub fn add_net(&mut self, name: String, subnet_number: i32, contains_plane: bool) -> &mut Net {
        let class = self.default_net_class();

        self.nets.add(name, subnet_number, contains_plane, class)
    }

    fn new_net_class_from_default(&mut self, class: usize) -> usize {
        let default = self.default_net_class();
        let clearance = self.net_classes.get(default).trace_clearance_class();
        let width = self.net_classes.get(default).trace_half_width(0);
        let via_rule = self.default_via_rule();

        let result = self.net_classes.get_mut(class);
        result.set_trace_clearance_class(clearance);
        result.set_via_rule(via_rule);
        result.set_trace_half_width(width);

        class
    }

    pub fn new_net_class(&mut self) -> usize {
        let class = self.net_classes.append_unnamed(&self.layer_structure);

        self.new_net_class_from_default(class)
    }

    pub fn new_named_net_class(&mut self, name: String) -> usize {
        let class = self.net_classes.append(name, &self.layer_structure, false);

        self.new_net_class_from_default(class)
    }

    pub fn create_default_via_rule(
        &mut self,
        net_class: usize,
        name: String,
        padstacks: Option<&Padstacks>,
    ) {
        let mut rule = ViaRule::new(name);
        let default_via_class = self
            .net_classes
            .get(net_class)
            .default_item_clearance_classes
            .get(ItemClass::Via);

        for index in 0..self.via_infos.count() {
            let via = self.via_infos.id_at(index);
            let info = self.via_infos.get(via);

            if info.clearance_class_index() != default_via_class {
                continue;
            }

            let padstacks = padstacks.expect("via padstacks");
            let padstack = padstacks.get(info.padstack()).expect("via padstack");
            let from = padstack.from_layer();
            let to = padstack.to_layer();

            match rule.layer_range(from, to, &self.via_infos, padstacks) {
                Some(existing) => {
                    let new_width = padstack.shape(from).expect("via shape").max_width();
                    let existing_width = padstacks
                        .get(self.via_infos.get(existing).padstack())
                        .and_then(|p| p.shape(from))
                        .expect("via shape")
                        .max_width();

                    if new_width < existing_width {
                        rule.remove_via(existing);
                        rule.append_via(via);
                    }
                }
                None => rule.append_via(via),
            }
        }

        let id = self.via_rules.push(rule);
        self.net_classes.get_mut(net_class).set_via_rule(Some(id));
    }

    pub fn create_default_net_class(&mut self) {
        let class = self
            .net_classes
            .append("default".to_string(), &self.layer_structure, false);
        let default_class = self.net_classes.get_mut(class);
        default_class.set_trace_half_width(1500);
        default_class.set_trace_clearance_class(1);
    }

    pub fn append_net_class(&mut self) -> usize {
        let class = self.net_classes.append_unnamed(&self.layer_structure);
        let default = self.net_classes.get(self.net_classes.id_at(0)).clone();
        let result = self.net_classes.get_mut(class);
        result.set_via_rule(default.via_rule());
        result.set_trace_half_width(default.trace_half_width(0));
        result.set_trace_clearance_class(default.trace_clearance_class());

        class
    }

    pub fn append_named_net_class(&mut self, name: String) -> usize {
        if let Some(found) = self.net_classes.find_by_name(&name) {
            return found;
        }

        let class = self.net_classes.append(name, &self.layer_structure, false);
        let default = self.net_classes.get(self.net_classes.id_at(0)).clone();
        let result = self.net_classes.get_mut(class);
        result.default_item_clearance_classes = default.default_item_clearance_classes.clone();
        result.set_via_rule(default.via_rule());
        result.set_trace_half_width(default.trace_half_width(0));
        result.set_trace_clearance_class(default.trace_clearance_class());

        class
    }

    pub fn default_via_rule(&self) -> Option<usize> {
        self.via_rules.ids().first().copied()
    }

    pub fn via_rule_by_name(&self, name: &str) -> Option<usize> {
        self.via_rules
            .iter()
            .find(|(_, r)| r.name == name)
            .map(|(id, _)| id)
    }

    pub fn change_clearance_class_index(&mut self, from_index: i32, to_index: i32) {
        let ids: Vec<usize> = (0..self.net_classes.count())
            .map(|i| self.net_classes.id_at(i))
            .collect();

        for id in ids {
            let class = self.net_classes.get_mut(id);

            if class.trace_clearance_class() == from_index {
                class.set_trace_clearance_class(to_index);
            }

            replace_item_classes(&mut class.default_item_clearance_classes, |c| {
                (c == from_index).then_some(to_index)
            });
        }

        for index in 0..self.via_infos.count() {
            let via = self.via_infos.id_at(index);
            let info = self.via_infos.get_mut(via);

            if info.clearance_class_index() == from_index {
                info.set_clearance_class_index(to_index);
            }
        }
    }

    pub fn clearance_class_in_use(&self, index: i32) -> bool {
        let in_classes = self.net_classes.iter().any(|(_, c)| {
            c.trace_clearance_class() == index
                || ItemClass::VALUES
                    .iter()
                    .any(|&ic| c.default_item_clearance_classes.get(ic) == index)
        });

        in_classes
            || self
                .via_infos
                .iter()
                .any(|(_, v)| v.clearance_class_index() == index)
    }

    pub fn remove_clearance_class(&mut self, index: i32, used_by_board_items: bool) -> bool {
        if used_by_board_items || self.clearance_class_in_use(index) {
            return false;
        }

        let ids: Vec<usize> = (0..self.net_classes.count())
            .map(|i| self.net_classes.id_at(i))
            .collect();

        for id in ids {
            let class = self.net_classes.get_mut(id);

            if class.trace_clearance_class() > index {
                class.set_trace_clearance_class(class.trace_clearance_class() - 1);
            }

            replace_item_classes(&mut class.default_item_clearance_classes, |c| {
                (c > index).then_some(c - 1)
            });
        }

        for i in 0..self.via_infos.count() {
            let via = self.via_infos.id_at(i);
            let info = self.via_infos.get_mut(via);

            if info.clearance_class_index() > index {
                info.set_clearance_class_index(info.clearance_class_index() - 1);
            }
        }

        self.clearance_matrix.remove_class(index as usize);

        true
    }

    pub fn pin_edge_to_turn_dist(&self) -> f64 {
        self.pin_edge_to_turn_dist
    }

    pub fn set_pin_edge_to_turn_dist(&mut self, value: f64) {
        self.pin_edge_to_turn_dist = value;
    }

    pub fn ignore_conduction(&self) -> bool {
        self.ignore_conduction
    }

    pub fn set_ignore_conduction(&mut self, value: bool) {
        self.ignore_conduction = value;
    }

    pub fn trace_angle_restriction(&self) -> AngleRestriction {
        self.trace_angle_restriction
    }

    pub fn set_trace_angle_restriction(&mut self, restriction: AngleRestriction) {
        self.trace_angle_restriction = restriction;
    }

    pub fn use_slow_autoroute_algorithm(&self) -> bool {
        self.use_slow_autoroute_algorithm
    }

    pub fn set_use_slow_autoroute_algorithm(&mut self, value: bool) {
        self.use_slow_autoroute_algorithm = value;
    }

    pub fn default_via_diameter(&self, padstacks: Option<&Padstacks>) -> f64 {
        let Some(rule) = self.default_via_rule() else {
            return 0.0;
        };

        let rule = self.via_rules.get(rule);

        if rule.via_count() == 0 {
            return 0.0;
        }

        let padstack = padstacks
            .expect("via padstacks")
            .get(self.via_infos.get(rule.via(0)).padstack())
            .expect("via padstack");
        let first = padstack
            .shape(padstack.from_layer())
            .expect("via shape")
            .max_width();
        let last = padstack
            .shape(padstack.to_layer())
            .expect("via shape")
            .max_width();

        first.max(last)
    }
}

fn replace_item_classes(
    classes: &mut DefaultItemClearanceClasses,
    change: impl Fn(i32) -> Option<i32>,
) {
    for item_class in ItemClass::VALUES {
        if let Some(new) = change(classes.get(item_class)) {
            classes.set(item_class, new);
        }
    }
}
