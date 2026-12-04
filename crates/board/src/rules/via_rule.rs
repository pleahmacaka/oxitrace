// ported from: rules/ViaRule.java

use super::via_infos::ViaInfos;
use crate::library::Padstacks;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViaRule {
    pub name: String,
    list: Vec<usize>,
}

impl ViaRule {
    pub fn new(name: String) -> ViaRule {
        ViaRule {
            name,
            list: Vec::new(),
        }
    }

    pub fn append_via(&mut self, via: usize) {
        self.list.push(via);
    }

    pub fn remove_via(&mut self, via: usize) -> bool {
        match self.list.iter().position(|&v| v == via) {
            Some(index) => {
                self.list.remove(index);

                true
            }
            None => false,
        }
    }

    pub fn via_count(&self) -> usize {
        self.list.len()
    }

    pub fn via(&self, index: usize) -> usize {
        self.list[index]
    }

    pub fn vias(&self) -> &[usize] {
        &self.list
    }

    pub fn contains(&self, via: usize) -> bool {
        self.list.contains(&via)
    }

    pub fn contains_padstack(&self, padstack: i32, via_infos: &ViaInfos) -> bool {
        self.list
            .iter()
            .any(|&v| via_infos.get(v).padstack() == padstack)
    }

    pub fn layer_range(
        &self,
        from_layer: i32,
        to_layer: i32,
        via_infos: &ViaInfos,
        padstacks: &Padstacks,
    ) -> Option<usize> {
        self.list.iter().copied().find(|&v| {
            let padstack = padstacks
                .get(via_infos.get(v).padstack())
                .expect("via padstack");

            padstack.from_layer() == from_layer && padstack.to_layer() == to_layer
        })
    }

    pub fn swap(&mut self, first: usize, second: usize) -> bool {
        let index1 = self.list.iter().position(|&v| v == first);
        let index2 = self.list.iter().position(|&v| v == second);

        match (index1, index2) {
            (Some(a), Some(b)) => {
                self.list.swap(a, b);

                true
            }
            _ => false,
        }
    }
}
