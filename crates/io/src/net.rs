// ported from: io/specctra/parser/Net.java

use std::cmp::Ordering;
use std::collections::BTreeSet;

pub(crate) fn java_compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetId {
    pub name: String,
    pub subnet_number: i32,
}

impl NetId {
    pub fn new(name: &str, subnet_number: i32) -> NetId {
        NetId {
            name: name.to_string(),
            subnet_number,
        }
    }
}

impl Ord for NetId {
    fn cmp(&self, other: &Self) -> Ordering {
        java_compare(&self.name, &other.name).then(self.subnet_number.cmp(&other.subnet_number))
    }
}

impl PartialOrd for NetId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetPin {
    pub component_name: String,
    pub pin_name: String,
}

impl NetPin {
    pub fn new(component_name: String, pin_name: String) -> NetPin {
        NetPin {
            component_name,
            pin_name,
        }
    }
}

impl Ord for NetPin {
    fn cmp(&self, other: &Self) -> Ordering {
        java_compare(&self.component_name, &other.component_name)
            .then_with(|| java_compare(&self.pin_name, &other.pin_name))
    }
}

impl PartialOrd for NetPin {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug)]
pub struct Net {
    pub id: NetId,
    pins: Option<BTreeSet<NetPin>>,
}

impl Net {
    pub fn new(id: NetId) -> Net {
        Net { id, pins: None }
    }

    pub fn pins(&self) -> Option<&BTreeSet<NetPin>> {
        self.pins.as_ref()
    }

    pub fn set_pins(&mut self, pins: impl IntoIterator<Item = NetPin>) {
        self.pins = Some(pins.into_iter().collect());
    }
}
