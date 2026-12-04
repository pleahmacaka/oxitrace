// ported from: autoroute/maze/MazeListElement.java

use std::cmp::Ordering;

use oxitrace_geometry::FloatLine;

use super::maze_search_element::Adjustment;
use crate::expansion::{ExpandableObject, RoomId};

#[derive(Clone, Debug)]
pub struct MazeListElement {
    pub door: ExpandableObject,
    pub section_no_of_door: usize,
    pub backtrack_door: Option<ExpandableObject>,
    pub section_no_of_backtrack_door: usize,
    pub expansion_value: f64,
    pub sorting_value: f64,
    pub next_room: Option<RoomId>,
    pub shape_entry: FloatLine,
    pub room_ripped: bool,
    pub adjustment: Adjustment,
    pub already_checked: bool,
    pub ripup_cost: i32,
}

impl MazeListElement {
    pub fn compare_to(
        &self,
        other: &MazeListElement,
        door_id: i32,
        other_door_id: i32,
    ) -> Ordering {
        self.compare_values(other).then_with(|| {
            door_id
                .cmp(&other_door_id)
                .then(self.section_no_of_door.cmp(&other.section_no_of_door))
        })
    }

    pub fn compare_values(&self, other: &MazeListElement) -> Ordering {
        if self.sorting_value < other.sorting_value {
            return Ordering::Less;
        }

        if self.sorting_value > other.sorting_value {
            return Ordering::Greater;
        }

        if self.expansion_value < other.expansion_value {
            return Ordering::Less;
        }

        if self.expansion_value > other.expansion_value {
            return Ordering::Greater;
        }

        Ordering::Equal
    }
}
