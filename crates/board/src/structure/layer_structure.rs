// ported from: board/model/structure/LayerStructure.java

use super::layer::Layer;

#[derive(Clone, Debug, PartialEq)]
pub struct LayerStructure {
    pub layers: Vec<Layer>,
}

impl LayerStructure {
    pub fn new(layers: Vec<Layer>) -> LayerStructure {
        LayerStructure { layers }
    }

    pub fn get_no(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|l| l.name == name)
    }

    pub fn signal_layer_count(&self) -> usize {
        self.layers.iter().filter(|l| l.is_signal).count()
    }

    pub fn get_signal_layer(&self, no: usize) -> usize {
        self.layers
            .iter()
            .enumerate()
            .filter(|(_, l)| l.is_signal)
            .nth(no)
            .map_or(self.layers.len() - 1, |(i, _)| i)
    }

    pub fn get_signal_layer_no(&self, layer: usize) -> Option<usize> {
        (layer < self.layers.len())
            .then(|| self.layers[..layer].iter().filter(|l| l.is_signal).count())
    }

    pub fn get_layer_no(&self, signal_layer_no: usize) -> usize {
        self.get_signal_layer(signal_layer_no)
    }

    pub fn get_layer_z_mm(&self, layer_no: i32) -> Option<f64> {
        usize::try_from(layer_no)
            .ok()
            .and_then(|i| self.layers.get(i))
            .and_then(|l| l.z_mm)
    }

    pub fn via_length_mm(&self, first_layer: i32, last_layer: i32) -> f64 {
        if first_layer == last_layer {
            return 0.0;
        }

        match (
            self.get_layer_z_mm(first_layer),
            self.get_layer_z_mm(last_layer),
        ) {
            (Some(first), Some(last)) => (last - first).abs(),
            _ => 0.0,
        }
    }
}
