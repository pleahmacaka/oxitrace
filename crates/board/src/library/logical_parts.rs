// ported from: core/library/LogicalParts.java

use super::logical_part::{LogicalPart, PartPin};
use crate::java_string::equals_ignore_case;

#[derive(Clone, Debug, Default)]
pub struct LogicalParts {
    parts: Vec<LogicalPart>,
}

impl LogicalParts {
    pub fn new() -> LogicalParts {
        LogicalParts::default()
    }

    pub fn add(&mut self, name: String, mut part_pins: Vec<PartPin>) -> &LogicalPart {
        part_pins.sort_by_key(|p| p.pin_index);
        let id = self.parts.len() as i32 + 1;
        self.parts.push(LogicalPart::new(name, id, part_pins));

        self.parts.last().expect("just added")
    }

    pub fn get_by_name(&self, name: &str) -> Option<&LogicalPart> {
        self.parts.iter().find(|p| p.name == name).or_else(|| {
            self.parts
                .iter()
                .find(|p| equals_ignore_case(&p.name, name))
        })
    }

    pub fn get(&self, part_id: i32) -> Option<&LogicalPart> {
        usize::try_from(part_id - 1)
            .ok()
            .and_then(|i| self.parts.get(i))
    }

    pub fn count(&self) -> usize {
        self.parts.len()
    }
}
