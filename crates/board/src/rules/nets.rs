// ported from: rules/Nets.java

use super::net::Net;

#[derive(Clone, Debug, Default)]
pub struct Nets {
    nets: Vec<Net>,
}

impl Nets {
    pub const MAX_LEGAL_NET_NUMBER: i32 = 9_999_999;
    pub const HIDDEN_NET_NUMBER: i32 = 10_000_001;

    pub fn new() -> Nets {
        Nets::default()
    }

    pub fn is_normal_net_number(net_number: i32) -> bool {
        net_number > 0 && net_number <= Self::MAX_LEGAL_NET_NUMBER
    }

    pub fn max_net_number(&self) -> i32 {
        self.nets.len() as i32
    }

    pub fn get_subnet(&self, name: &str, subnet_number: i32) -> Option<&Net> {
        self.nets
            .iter()
            .find(|n| n.subnet_number == subnet_number && n.name == name)
    }

    pub fn get_by_name(&self, name: &str) -> Vec<&Net> {
        self.nets.iter().filter(|n| n.name == name).collect()
    }

    pub fn get(&self, net_number: i32) -> Option<&Net> {
        usize::try_from(net_number - 1)
            .ok()
            .and_then(|i| self.nets.get(i))
    }

    pub fn get_mut(&mut self, net_number: i32) -> Option<&mut Net> {
        usize::try_from(net_number - 1)
            .ok()
            .and_then(|i| self.nets.get_mut(i))
    }

    pub fn all(&self) -> &[Net] {
        &self.nets
    }

    pub fn add(
        &mut self,
        name: String,
        subnet_number: i32,
        contains_plane: bool,
        default_net_class: usize,
    ) -> &mut Net {
        let number = self.nets.len() as i32 + 1;
        self.nets.push(Net::new(
            name,
            subnet_number,
            number,
            contains_plane,
            default_net_class,
        ));

        self.nets.last_mut().expect("just added")
    }
}
