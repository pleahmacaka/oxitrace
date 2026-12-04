// ported from: board/model/structure/Components.java

use oxitrace_geometry::{FloatPoint, IntPoint, Point, Vector};

use super::component::Component;
use crate::datastructures::{Storable, UndoableObjects};

#[derive(Clone, Debug, Default)]
pub struct Components {
    undo_list: UndoableObjects<Component>,
    component_arr: Vec<Component>,
    flip_style_rotate_first: bool,
}

impl Components {
    pub fn new() -> Components {
        Components::default()
    }

    pub fn add_precise(
        &mut self,
        name: String,
        exact_location: Option<FloatPoint>,
        rotation_in_degree: f64,
        on_front: bool,
        packages: (Option<i32>, Option<i32>),
        position_fixed: bool,
        part_number: Option<String>,
    ) -> &Component {
        let id = self.component_arr.len() as i32 + 1;
        let component = Component::new(
            name,
            exact_location,
            rotation_in_degree,
            on_front,
            packages,
            id,
            position_fixed,
            part_number,
        );
        self.undo_list.insert(component.clone());
        self.component_arr.push(component);

        self.component_arr.last().expect("just added")
    }

    pub fn add(
        &mut self,
        name: String,
        location: Option<&Point>,
        rotation_in_degree: f64,
        on_front: bool,
        packages: (Option<i32>, Option<i32>),
        position_fixed: bool,
        part_number: Option<String>,
    ) -> &Component {
        self.add_precise(
            name,
            location.map(Point::to_float),
            rotation_in_degree,
            on_front,
            packages,
            position_fixed,
            part_number,
        )
    }

    pub fn add_unnamed(
        &mut self,
        location: Option<&Point>,
        rotation: f64,
        on_front: bool,
        package: Option<i32>,
    ) -> &Component {
        let name = format!("Component#{}", self.component_arr.len() + 1);

        self.add(
            name,
            location,
            rotation,
            on_front,
            (package, package),
            false,
            None,
        )
    }

    pub fn copy(
        &mut self,
        original_id: i32,
        translation: &Vector,
        package: Option<i32>,
    ) -> &Component {
        let original = self.get(original_id).clone();
        let offset = translation.to_float();
        let location = original.exact_location().expect("placed component");
        let translated = FloatPoint::new(location.x + offset.x, location.y + offset.y);

        self.add_precise(
            format!("Component#{}", self.component_arr.len() + 1),
            Some(translated),
            original.rotation_in_degree(),
            original.placed_on_front(),
            (package, package),
            false,
            original.part_number().map(str::to_string),
        )
    }

    pub fn get_by_name(&self, name: &str) -> Option<&Component> {
        self.component_arr.iter().find(|c| c.name == name)
    }

    pub fn get(&self, component_id: i32) -> &Component {
        &self.component_arr[(component_id - 1) as usize]
    }

    pub fn count(&self) -> usize {
        self.component_arr.len()
    }

    pub fn all(&self) -> &[Component] {
        &self.component_arr
    }

    pub fn generate_snapshot(&mut self) {
        self.undo_list.generate_snapshot();
    }

    pub fn pop_snapshot(&mut self) -> bool {
        self.undo_list.pop_snapshot()
    }

    pub fn undo(&mut self) -> bool {
        if !self.undo_list.undo(None, None) {
            return false;
        }

        self.restore_component_arr_from_undo_list();

        true
    }

    pub fn redo(&mut self) -> bool {
        if !self.undo_list.redo(None, None) {
            return false;
        }

        self.restore_component_arr_from_undo_list();

        true
    }

    fn restore_component_arr_from_undo_list(&mut self) {
        let restored: Vec<Component> = self.undo_list.iter().cloned().collect();

        for component in restored {
            let index = (component.id - 1) as usize;
            self.component_arr[index] = component;
        }
    }

    fn modify(&mut self, component_id: i32, change: impl Fn(&mut Component, bool)) {
        let flip = self.flip_style_rotate_first;
        let index = (component_id - 1) as usize;
        let key = self.component_arr[index].key();
        self.undo_list.save_for_undo(&key);

        if let Some(stored) = self.undo_list.get_mut(&key)
            && stored.id == component_id
        {
            change(stored, flip);
        }

        change(&mut self.component_arr[index], flip);
    }

    pub fn move_by(&mut self, component_id: i32, vector: &Vector) {
        self.modify(component_id, |c, _| c.translate_by(vector));
    }

    pub fn turn_90_degree(&mut self, component_id: i32, factor: i32, pole: IntPoint) {
        self.modify(component_id, |c, flip| c.turn_90_degree(factor, pole, flip));
    }

    pub fn rotate(&mut self, component_id: i32, rotation_in_degree: f64, pole: IntPoint) {
        self.modify(component_id, |c, flip| {
            c.rotate(rotation_in_degree, pole, flip)
        });
    }

    pub fn change_side(&mut self, component_id: i32, pole: IntPoint) {
        self.modify(component_id, |c, flip| c.change_side(pole, flip));
    }

    pub fn set_logical_part(&mut self, component_id: i32, logical_part: Option<i32>) {
        let index = (component_id - 1) as usize;
        let key = self.component_arr[index].key();

        if let Some(stored) = self.undo_list.get_mut(&key)
            && stored.id == component_id
        {
            stored.set_logical_part(logical_part);
        }

        self.component_arr[index].set_logical_part(logical_part);
    }

    pub fn flip_style_rotate_first(&self) -> bool {
        self.flip_style_rotate_first
    }

    pub fn set_flip_style_rotate_first(&mut self, value: bool) {
        self.flip_style_rotate_first = value;
    }
}
