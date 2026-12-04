// ported from: autoroute/maze/MazeSearchElement.java

use crate::expansion::ExpandableObject;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Adjustment {
    #[default]
    None,
    Right,
    Left,
}

#[derive(Clone, Debug, Default)]
pub struct MazeSearchElement {
    pub is_occupied: bool,
    pub backtrack_door: Option<ExpandableObject>,
    pub section_no_of_backtrack_door: usize,
    pub room_ripped: bool,
    pub adjustment: Adjustment,
    pub ripup_cost: i32,
}

impl MazeSearchElement {
    pub fn reset(&mut self) {
        *self = MazeSearchElement::default();
    }
}
