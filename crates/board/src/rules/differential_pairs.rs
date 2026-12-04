// ported from: rules/DifferentialPairs.java

use std::collections::BTreeMap;

use super::differential_pair::{DifferentialPair, PairNet};
use super::nets::Nets;
use crate::java_string::equals_ignore_case;

#[derive(Clone, Debug, Default)]
pub struct DifferentialPairs {
    pairs_by_name: Vec<(String, DifferentialPair)>,
    pairs_by_net_number: BTreeMap<i32, DifferentialPair>,
}

fn same_identity(a: &DifferentialPair, b: &DifferentialPair) -> bool {
    a.base_name == b.base_name
        && a.positive_net.net_number == b.positive_net.net_number
        && a.negative_net.net_number == b.negative_net.net_number
}

fn subnet_numbers(net: &PairNet, nets: &Nets) -> Vec<i32> {
    nets.get_by_name(&net.name)
        .into_iter()
        .map(|n| n.net_number)
        .collect()
}

impl DifferentialPairs {
    fn by_name(&self, name: &str) -> Option<&DifferentialPair> {
        self.pairs_by_name
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, p)| p)
    }

    pub fn add(&mut self, pair: DifferentialPair, nets: &Nets) -> Result<(), String> {
        if let Some(existing) = self.by_name(&pair.base_name)
            && !same_identity(existing, &pair)
        {
            return Err(format!(
                "Differential pair {} is already registered with different nets ({}, {})",
                pair.base_name, existing.positive_net.name, existing.negative_net.name
            ));
        }

        self.check_net_availability(&pair.positive_net, &pair, nets)?;
        self.check_net_availability(&pair.negative_net, &pair, nets)?;

        match self
            .pairs_by_name
            .iter_mut()
            .find(|(k, _)| *k == pair.base_name)
        {
            Some((_, slot)) => *slot = pair.clone(),
            None => self
                .pairs_by_name
                .push((pair.base_name.clone(), pair.clone())),
        }

        self.index_subnets(&pair.positive_net, &pair, nets);
        self.index_subnets(&pair.negative_net, &pair, nets);

        Ok(())
    }

    fn check_net_availability(
        &self,
        net: &PairNet,
        pair: &DifferentialPair,
        nets: &Nets,
    ) -> Result<(), String> {
        if let Some(existing) = self.pairs_by_net_number.get(&net.net_number)
            && !same_identity(existing, pair)
        {
            return Err(format!(
                "Net {} is already registered in pair {}",
                net.name, existing.base_name
            ));
        }

        for subnet in nets.get_by_name(&net.name) {
            if let Some(existing) = self.pairs_by_net_number.get(&subnet.net_number)
                && !same_identity(existing, pair)
            {
                return Err(format!(
                    "Net {} is already registered in pair {}",
                    subnet.name, existing.base_name
                ));
            }
        }

        Ok(())
    }

    fn index_subnets(&mut self, net: &PairNet, pair: &DifferentialPair, nets: &Nets) {
        self.pairs_by_net_number
            .insert(net.net_number, pair.clone());

        for number in subnet_numbers(net, nets) {
            self.pairs_by_net_number.insert(number, pair.clone());
        }
    }

    fn remove_subnets(&mut self, net: &PairNet, nets: &Nets) {
        self.pairs_by_net_number.remove(&net.net_number);

        for number in subnet_numbers(net, nets) {
            self.pairs_by_net_number.remove(&number);
        }
    }

    pub fn get(&self, base_name: &str) -> Option<&DifferentialPair> {
        self.by_name(base_name).or_else(|| {
            self.pairs_by_name
                .iter()
                .find(|(k, _)| equals_ignore_case(k, base_name))
                .map(|(_, p)| p)
        })
    }

    pub fn find_for_net(&self, net_number: i32) -> Option<&DifferentialPair> {
        self.pairs_by_net_number.get(&net_number)
    }

    pub fn remove(&mut self, pair: &DifferentialPair, nets: &Nets) -> bool {
        let Some(index) = self
            .pairs_by_name
            .iter()
            .position(|(k, p)| *k == pair.base_name && same_identity(p, pair))
        else {
            return false;
        };

        let (_, existing) = self.pairs_by_name.remove(index);
        self.remove_subnets(&existing.positive_net, nets);
        self.remove_subnets(&existing.negative_net, nets);

        true
    }

    pub fn all(&self) -> Vec<&DifferentialPair> {
        self.pairs_by_name.iter().map(|(_, p)| p).collect()
    }

    pub fn count(&self) -> usize {
        self.pairs_by_name.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs_by_name.is_empty()
    }

    pub fn clear(&mut self) {
        self.pairs_by_name.clear();
        self.pairs_by_net_number.clear();
    }
}
