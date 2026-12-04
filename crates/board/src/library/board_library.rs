// ported from: core/library/BoardLibrary.java

use super::logical_parts::LogicalParts;
use super::packages::Packages;
use super::padstack::Padstack;
use super::padstacks::Padstacks;

#[derive(Clone, Debug)]
pub struct BoardLibrary {
    pub padstacks: Option<Padstacks>,
    pub packages: Option<Packages>,
    pub logical_parts: LogicalParts,
    via_padstacks: Option<Vec<i32>>,
}

impl BoardLibrary {
    pub fn new(padstacks: Option<Padstacks>, packages: Option<Packages>) -> BoardLibrary {
        BoardLibrary {
            padstacks,
            packages,
            logical_parts: LogicalParts::new(),
            via_padstacks: None,
        }
    }

    pub fn via_padstack_count(&self) -> usize {
        self.via_padstacks.as_ref().map_or(0, Vec::len)
    }

    pub fn via_padstack(&self, no: usize) -> Option<&Padstack> {
        let id = *self.via_padstacks.as_ref()?.get(no)?;

        self.padstacks.as_ref()?.get(id)
    }

    pub fn via_padstack_by_name(&self, name: &str) -> Option<&Padstack> {
        self.via_padstacks
            .as_ref()?
            .iter()
            .filter_map(|&id| self.padstacks.as_ref()?.get(id))
            .find(|p| p.name == name)
    }

    pub fn via_padstack_ids(&self) -> &[i32] {
        self.via_padstacks.as_deref().unwrap_or_default()
    }

    pub fn set_via_padstacks(&mut self, padstack_ids: Vec<i32>) {
        self.via_padstacks = Some(padstack_ids);
    }

    pub fn add_via_padstack(&mut self, padstack_id: i32) -> bool {
        let name = match self.padstacks.as_ref().and_then(|p| p.get(padstack_id)) {
            Some(p) => p.name.clone(),
            None => return false,
        };

        if self.via_padstack_by_name(&name).is_some() {
            return false;
        }

        self.via_padstacks
            .get_or_insert_with(Vec::new)
            .push(padstack_id);

        true
    }

    pub fn remove_via_padstack(&mut self, padstack_id: i32) -> bool {
        let Some(vias) = self.via_padstacks.as_mut() else {
            return false;
        };

        match vias.iter().position(|&id| id == padstack_id) {
            Some(index) => {
                vias.remove(index);

                true
            }
            None => false,
        }
    }

    pub fn mirrored_via_padstack(&self, via_padstack_id: i32) -> Option<i32> {
        let padstacks = self.padstacks.as_ref()?;
        let layer_count = padstacks.layer_count as i32;
        let via = padstacks.get(via_padstack_id)?;

        if via.from_layer() == 0 && via.to_layer() == layer_count - 1 {
            return Some(via_padstack_id);
        }

        let new_from = layer_count - via.to_layer() - 1;
        let new_to = layer_count - via.from_layer() - 1;

        self.via_padstack_ids().iter().copied().find(|&id| {
            padstacks
                .get(id)
                .is_some_and(|p| p.from_layer() == new_from && p.to_layer() == new_to)
        })
    }
}
