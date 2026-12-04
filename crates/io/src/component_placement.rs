// ported from: io/specctra/parser/ComponentPlacement.java

use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct ItemClearanceInfo {
    pub name: String,
    pub clearance_class: String,
}

pub type ClearanceInfos = BTreeMap<String, ItemClearanceInfo>;

#[derive(Clone, Debug)]
pub struct ComponentLocation {
    pub name: String,
    pub coor: Option<[f64; 2]>,
    pub is_front: bool,
    pub rotation: f64,
    pub position_fixed: bool,
    pub pin_infos: ClearanceInfos,
    pub keepout_infos: ClearanceInfos,
    pub via_keepout_infos: ClearanceInfos,
    pub place_keepout_infos: ClearanceInfos,
    pub part_number: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ComponentPlacement {
    pub lib_name: String,
    pub locations: Vec<ComponentLocation>,
}
