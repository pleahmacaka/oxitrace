// ported from: rules/ClearanceMatrix.java

use crate::java_string::equals_ignore_case;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    name: String,
    column: Vec<Vec<i32>>,
    max_value: Vec<i32>,
}

impl Row {
    fn new(name: String, class_count: usize, layer_count: usize) -> Row {
        Row {
            name,
            column: vec![vec![0; layer_count]; class_count],
            max_value: vec![0; layer_count],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClearanceMatrix {
    layer_count: usize,
    max_value_on_layer: Vec<i32>,
    class_count: usize,
    rows: Vec<Row>,
}

impl ClearanceMatrix {
    pub const CLEARANCE_SAFETY_MARGIN: i32 = 16;

    pub fn new(class_count: usize, layer_count: usize, names: &[String]) -> ClearanceMatrix {
        let class_count = class_count.max(1);

        ClearanceMatrix {
            layer_count,
            max_value_on_layer: vec![0; layer_count],
            class_count,
            rows: (0..class_count)
                .map(|i| Row::new(names[i].clone(), class_count, layer_count))
                .collect(),
        }
    }

    pub fn default_instance(layer_count: usize, default_value: i32) -> ClearanceMatrix {
        let names = ["null".to_string(), "default".to_string()];
        let mut result = ClearanceMatrix::new(2, layer_count, &names);
        result.set_default_value(default_value);

        result
    }

    pub fn get_no(&self, name: &str) -> Option<usize> {
        self.rows[..self.class_count]
            .iter()
            .position(|r| equals_ignore_case(&r.name, name))
    }

    pub fn name(&self, clearance_class_index: usize) -> Option<&str> {
        self.rows
            .get(clearance_class_index)
            .map(|r| r.name.as_str())
    }

    pub fn set_default_value(&mut self, value: i32) {
        for layer in 0..self.layer_count {
            self.set_default_value_on_layer(layer, value);
        }
    }

    pub fn set_default_value_on_layer(&mut self, layer: usize, value: i32) {
        for i in 1..self.class_count {
            for j in 1..self.class_count {
                self.set_value_on_layer(i, j, layer, value);
            }
        }
    }

    pub fn set_value(&mut self, class_i: usize, class_j: usize, value: i32) {
        for layer in 0..self.layer_count {
            self.set_value_on_layer(class_i, class_j, layer, value);
        }
    }

    pub fn set_value_on_layer(&mut self, class_i: usize, class_j: usize, layer: usize, value: i32) {
        let mut value = value.max(0);

        if value % 2 != 0 {
            if value == i32::MAX {
                value -= 1;
            } else {
                value += 1;
            }
        }

        let row = &mut self.rows[class_j];
        row.column[class_i][layer] = value;
        row.max_value[layer] = row.max_value[layer].max(value);
        self.max_value_on_layer[layer] = self.max_value_on_layer[layer].max(value);
    }

    pub fn set_inner_value(&mut self, class_i: usize, class_j: usize, value: i32) {
        for layer in 1..self.layer_count.saturating_sub(1) {
            self.set_value_on_layer(class_i, class_j, layer, value);
        }
    }

    pub fn value(&self, class_i: i32, class_j: i32, layer: i32, add_safety_margin: bool) -> i32 {
        let in_range = |v: i32, n: usize| v >= 0 && (v as usize) < n;

        if !in_range(class_i, self.class_count)
            || !in_range(class_j, self.class_count)
            || !in_range(layer, self.layer_count)
        {
            return 0;
        }

        let value = self.rows[class_j as usize].column[class_i as usize][layer as usize];

        if add_safety_margin {
            value.wrapping_add(Self::CLEARANCE_SAFETY_MARGIN)
        } else {
            value
        }
    }

    pub fn max_value(&self, class_i: i32, layer: i32) -> i32 {
        let i = class_i.max(0).min(self.class_count as i32 - 1) as usize;
        let layer = layer.max(0).min(self.layer_count as i32 - 1) as usize;

        self.rows[i].max_value[layer]
    }

    pub fn max_value_on_layer(&self, layer: i32) -> i32 {
        let layer = layer.max(0).min(self.layer_count as i32 - 1) as usize;

        self.max_value_on_layer[layer]
    }

    pub fn is_layer_dependent(&self, class_i: usize, class_j: usize) -> bool {
        let entry = &self.rows[class_j].column[class_i];

        entry[1..self.layer_count].iter().any(|&v| v != entry[0])
    }

    pub fn is_inner_layer_dependent(&self, class_i: usize, class_j: usize) -> bool {
        if self.layer_count <= 2 {
            return false;
        }

        let entry = &self.rows[class_j].column[class_i];

        entry[2..self.layer_count - 1]
            .iter()
            .any(|&v| v != entry[1])
    }

    pub fn is_interchangeable(&self, class_i: i32, class_j: i32) -> bool {
        let same_value = |other: (i32, i32), layer: i32| {
            self.value(other.0, class_i, layer, false) == self.value(other.1, class_j, layer, false)
        };

        (0..self.layer_count as i32).all(|layer| {
            same_value((class_i, class_j), layer)
                && (0..self.class_count as i32).all(|class| same_value((class, class), layer))
        })
    }

    pub fn class_count(&self) -> usize {
        self.class_count
    }

    pub fn layer_count(&self) -> usize {
        self.layer_count
    }

    pub fn clearance_compensation_value(&self, clearance_class_index: i32, layer: i32) -> i32 {
        (self.value(clearance_class_index, clearance_class_index, layer, false) + 1) / 2
    }

    pub fn append_class(&mut self, class_name: &str) -> bool {
        if self.get_no(class_name).is_some() {
            return false;
        }

        let old_class_count = self.class_count;
        self.class_count += 1;

        for row in &mut self.rows {
            row.column.push(vec![0; self.layer_count]);
        }

        self.rows.push(Row::new(
            class_name.to_string(),
            self.class_count,
            self.layer_count,
        ));

        let old = old_class_count as i32;

        for i in 0..old_class_count {
            for j in 0..self.layer_count {
                let default_value = self.value(1, i as i32, j as i32, false);
                self.set_value_on_layer(old_class_count, i, j, default_value);
                self.set_value_on_layer(i, old_class_count, j, default_value);
            }
        }

        for j in 0..self.layer_count {
            let default_value = self.value(1, 1, j as i32, false);
            self.set_value_on_layer(old as usize, old as usize, j, default_value);
        }

        true
    }

    pub fn remove_class(&mut self, index: usize) {
        self.class_count -= 1;
        self.rows.remove(index);

        for row in &mut self.rows {
            row.column.remove(index);
        }

        self.recompute_max_values();
    }

    fn recompute_max_values(&mut self) {
        self.max_value_on_layer.fill(0);

        for row in &mut self.rows {
            for layer in 0..self.layer_count {
                let max = row.column.iter().map(|e| e[layer]).fold(0, i32::max);
                row.max_value[layer] = max;
                self.max_value_on_layer[layer] = self.max_value_on_layer[layer].max(max);
            }
        }
    }

    pub fn is_equal(&self, first: i32, second: i32) -> bool {
        if first == second {
            return true;
        }

        if first < 0
            || second < 0
            || first as usize >= self.class_count
            || second as usize >= self.class_count
        {
            return false;
        }

        let row1 = &self.rows[first as usize];
        let row2 = &self.rows[second as usize];

        (1..self.class_count).all(|i| row1.column[i] == row2.column[i])
    }
}
