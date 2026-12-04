// ported from: rules/ViaInfos.java

use super::via_info::ViaInfo;
use crate::registry::Registry;

#[derive(Clone, Debug, Default)]
pub struct ViaInfos {
    list: Registry<ViaInfo>,
}

impl ViaInfos {
    pub fn add(&mut self, via_info: ViaInfo) -> Option<usize> {
        if self.name_exists(via_info.name()) {
            return None;
        }

        Some(self.list.push(via_info))
    }

    pub fn push(&mut self, via_info: ViaInfo) -> usize {
        self.list.push(via_info)
    }

    pub fn count(&self) -> usize {
        self.list.count()
    }

    pub fn id_at(&self, index: usize) -> usize {
        self.list.id_at(index)
    }

    pub fn get(&self, id: usize) -> &ViaInfo {
        self.list.get(id)
    }

    pub fn get_mut(&mut self, id: usize) -> &mut ViaInfo {
        self.list.get_mut(id)
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.list
            .iter()
            .find(|(_, v)| v.name() == name)
            .map(|(id, _)| id)
    }

    pub fn name_exists(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    pub fn remove(&mut self, id: usize) -> bool {
        self.list.remove(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &ViaInfo)> {
        self.list.iter()
    }
}
