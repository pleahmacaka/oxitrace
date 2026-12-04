// ported from: io/specctra/parser/NetList.java

use std::collections::BTreeMap;

use crate::net::{Net, NetId, NetPin};

#[derive(Clone, Debug, Default)]
pub struct NetList {
    nets: BTreeMap<NetId, Net>,
}

impl NetList {
    pub fn contains(&self, net_id: &NetId) -> bool {
        self.nets.contains_key(net_id)
    }

    pub fn add_net(&mut self, net_id: NetId) -> Option<&Net> {
        if self.nets.contains_key(&net_id) {
            return None;
        }

        let net = Net::new(net_id.clone());

        Some(self.nets.entry(net_id).or_insert(net))
    }

    pub fn get_net_mut(&mut self, net_id: &NetId) -> Option<&mut Net> {
        self.nets.get_mut(net_id)
    }

    pub fn get_nets(&self, component_name: &str, pin_name: &str) -> Vec<&Net> {
        let search_pin = NetPin::new(component_name.to_string(), pin_name.to_string());

        self.nets
            .values()
            .filter(|n| n.pins().is_some_and(|p| p.contains(&search_pin)))
            .collect()
    }
}
