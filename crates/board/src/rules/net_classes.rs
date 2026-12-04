// ported from: rules/NetClasses.java

use super::net_class::NetClass;
use crate::registry::Registry;
use crate::structure::LayerStructure;

#[derive(Clone, Debug, Default)]
pub struct NetClasses {
    classes: Registry<NetClass>,
}

impl NetClasses {
    pub fn count(&self) -> usize {
        self.classes.count()
    }

    pub fn id_at(&self, index: usize) -> usize {
        self.classes.id_at(index)
    }

    pub fn get(&self, id: usize) -> &NetClass {
        self.classes.get(id)
    }

    pub fn get_mut(&mut self, id: usize) -> &mut NetClass {
        self.classes.get_mut(id)
    }

    pub fn find_by_name(&self, name: &str) -> Option<usize> {
        self.classes
            .iter()
            .find(|(_, c)| c.name() == name)
            .map(|(id, _)| id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &NetClass)> {
        self.classes.iter()
    }

    pub fn append(
        &mut self,
        name: String,
        layer_structure: &LayerStructure,
        ignored_by_autorouter: bool,
    ) -> usize {
        self.classes
            .push(NetClass::new(name, layer_structure, ignored_by_autorouter))
    }

    pub fn append_unnamed(&mut self, layer_structure: &LayerStructure) -> usize {
        let mut index = 0;

        let name = loop {
            index += 1;
            let candidate = format!("class{index}");

            if self.find_by_name(&candidate).is_none() {
                break candidate;
            }
        };

        self.append(name, layer_structure, false)
    }

    pub fn find(
        &self,
        trace_half_width: i32,
        trace_clearance_class: i32,
        via_rule: Option<usize>,
    ) -> Option<usize> {
        self.classes
            .iter()
            .find(|(_, c)| {
                c.trace_clearance_class() == trace_clearance_class
                    && c.via_rule() == via_rule
                    && (0..c.layer_count())
                        .all(|i| c.trace_half_width(i as i32) == trace_half_width)
            })
            .map(|(id, _)| id)
    }

    pub fn find_by_widths(
        &self,
        trace_half_width_arr: &[i32],
        trace_clearance_class: i32,
        via_rule: Option<usize>,
    ) -> Option<usize> {
        self.classes
            .iter()
            .find(|(_, c)| {
                c.trace_clearance_class() == trace_clearance_class
                    && c.via_rule() == via_rule
                    && trace_half_width_arr.len() == c.layer_count()
                    && (0..c.layer_count())
                        .all(|i| c.trace_half_width(i as i32) == trace_half_width_arr[i])
            })
            .map(|(id, _)| id)
    }

    pub fn remove(&mut self, id: usize) -> bool {
        self.classes.remove(id)
    }
}
