// ported from: rules/DefaultItemClearanceClasses.java

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemClass {
    None,
    Trace,
    Via,
    Pin,
    Smd,
    Area,
}

impl ItemClass {
    pub const VALUES: [ItemClass; 6] = [
        ItemClass::None,
        ItemClass::Trace,
        ItemClass::Via,
        ItemClass::Pin,
        ItemClass::Smd,
        ItemClass::Area,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultItemClearanceClasses {
    clearance_classes: [i32; 6],
}

impl Default for DefaultItemClearanceClasses {
    fn default() -> Self {
        let mut result = DefaultItemClearanceClasses {
            clearance_classes: [0; 6],
        };
        result.set_all(1);

        result
    }
}

impl DefaultItemClearanceClasses {
    pub fn get(&self, item_class: ItemClass) -> i32 {
        self.clearance_classes[item_class as usize]
    }

    pub fn set(&mut self, item_class: ItemClass, index: i32) {
        self.clearance_classes[item_class as usize] = index;
    }

    pub fn set_all(&mut self, index: i32) {
        for class in &mut self.clearance_classes[1..] {
            *class = index;
        }
    }
}
