// ported from: core/library/LogicalPart.java

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartPin {
    pub pin_index: i32,
    pub pin_name: String,
    pub gate_name: String,
    pub gate_swap_code: i32,
    pub gate_pin_name: String,
    pub gate_pin_swap_code: i32,
}

#[derive(Clone, Debug)]
pub struct LogicalPart {
    pub name: String,
    pub id: i32,
    part_pins: Vec<PartPin>,
}

impl LogicalPart {
    pub fn new(name: String, id: i32, part_pins: Vec<PartPin>) -> LogicalPart {
        LogicalPart {
            name,
            id,
            part_pins,
        }
    }

    pub fn pin_count(&self) -> usize {
        self.part_pins.len()
    }

    pub fn pin(&self, pin_index: usize) -> Option<&PartPin> {
        self.part_pins.get(pin_index)
    }
}
