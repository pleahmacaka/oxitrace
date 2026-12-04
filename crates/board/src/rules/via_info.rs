// ported from: rules/ViaInfo.java

use std::cmp::Ordering;

use crate::java_string;

#[derive(Clone, Debug, PartialEq)]
pub struct ViaInfo {
    name: String,
    padstack: i32,
    clearance_class_index: i32,
    attach_smd_allowed: bool,
}

impl ViaInfo {
    pub fn new(
        name: String,
        padstack: i32,
        clearance_class_index: i32,
        drill_to_smd_allowed: bool,
    ) -> ViaInfo {
        ViaInfo {
            name,
            padstack,
            clearance_class_index,
            attach_smd_allowed: drill_to_smd_allowed,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_name(&mut self, name: String) {
        self.name = name;
    }

    pub fn padstack(&self) -> i32 {
        self.padstack
    }

    pub fn set_padstack(&mut self, padstack: i32) {
        self.padstack = padstack;
    }

    pub fn clearance_class_index(&self) -> i32 {
        self.clearance_class_index
    }

    pub fn set_clearance_class_index(&mut self, index: i32) {
        self.clearance_class_index = index;
    }

    pub fn attach_smd_allowed(&self) -> bool {
        self.attach_smd_allowed
    }

    pub fn set_attach_smd_allowed(&mut self, value: bool) {
        self.attach_smd_allowed = value;
    }

    pub fn compare_to(&self, other: &ViaInfo) -> Ordering {
        java_string::compare(&self.name, &other.name)
    }
}
