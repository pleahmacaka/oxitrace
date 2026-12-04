// ported from: board/actions/ItemIdGenerator.java

const MAX_ID: i32 = i32::MAX / 2;

#[derive(Clone, Debug, Default)]
pub struct ItemIdGenerator {
    last_generated_id: i32,
}

impl ItemIdGenerator {
    pub fn new_id(&mut self) -> i32 {
        if self.last_generated_id >= MAX_ID {
            self.last_generated_id = 0;
        }

        self.last_generated_id += 1;

        self.last_generated_id
    }

    pub fn max_generated_id(&self) -> i32 {
        self.last_generated_id
    }
}
