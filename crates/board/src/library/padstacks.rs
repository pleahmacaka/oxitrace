// ported from: core/library/Padstacks.java

use super::convex_shape::ConvexShape;
use super::padstack::Padstack;
use crate::java_string::equals_ignore_case;

#[derive(Clone, Debug)]
pub struct Padstacks {
    pub layer_count: usize,
    padstacks: Vec<Padstack>,
}

impl Padstacks {
    pub fn new(layer_count: usize) -> Padstacks {
        Padstacks {
            layer_count,
            padstacks: Vec::new(),
        }
    }

    pub fn get_by_name(&self, name: &str) -> Option<&Padstack> {
        self.padstacks.iter().find(|p| p.name == name).or_else(|| {
            self.padstacks
                .iter()
                .find(|p| equals_ignore_case(&p.name, name))
        })
    }

    pub fn get(&self, padstack_id: i32) -> Option<&Padstack> {
        usize::try_from(padstack_id - 1)
            .ok()
            .and_then(|i| self.padstacks.get(i))
    }

    pub fn get_mut(&mut self, padstack_id: i32) -> Option<&mut Padstack> {
        usize::try_from(padstack_id - 1)
            .ok()
            .and_then(|i| self.padstacks.get_mut(i))
    }

    pub fn count(&self) -> usize {
        self.padstacks.len()
    }

    pub fn all(&self) -> &[Padstack] {
        &self.padstacks
    }

    pub fn max_drill_radius(&self) -> f64 {
        self.padstacks
            .iter()
            .fold(0.0, |max: f64, p| max.max(p.drill_radius()))
    }

    pub fn add(
        &mut self,
        name: String,
        shapes: Vec<Option<ConvexShape>>,
        auxiliary_shapes: Option<Vec<Option<Vec<ConvexShape>>>>,
        drill_allowed: bool,
        placed_absolute: bool,
    ) -> &mut Padstack {
        let id = self.padstacks.len() as i32 + 1;
        self.padstacks.push(Padstack::new(
            name,
            id,
            shapes,
            auxiliary_shapes,
            drill_allowed,
            placed_absolute,
        ));

        self.padstacks.last_mut().expect("just added")
    }

    pub fn add_unnamed(
        &mut self,
        shapes: Vec<Option<ConvexShape>>,
        auxiliary_shapes: Option<Vec<Option<Vec<ConvexShape>>>>,
    ) -> &mut Padstack {
        let name = format!("padstack#{}", self.padstacks.len() + 1);

        self.add(name, shapes, auxiliary_shapes, false, false)
    }

    pub fn add_layer_range(
        &mut self,
        shape: ConvexShape,
        from_layer: i32,
        to_layer: i32,
    ) -> &mut Padstack {
        let mut shapes = vec![None; self.layer_count];
        let first = from_layer.max(0);
        let last = to_layer.min(self.layer_count as i32 - 1);

        for i in first..=last {
            shapes[i as usize] = Some(shape.clone());
        }

        self.add_unnamed(shapes, None)
    }
}
