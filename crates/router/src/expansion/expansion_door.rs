// ported from: autoroute/expansion/ExpansionDoor.java, autoroute/expansion/TargetItemExpansionDoor.java, autoroute/expansion/ExpandableObject.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::ItemKind;
use oxitrace_geometry::{FloatLine, Point, PolylineShapeOps, TileShape};
use slotmap::new_key_type;

use super::expansion_room::RoomId;
use crate::drill::{DrillId, DrillPageId};
use crate::maze::{AutorouteEngine, MazeSearchElement, TRACE_WIDTH_TOLERANCE};

new_key_type! {
    pub struct DoorId;
    pub struct TargetDoorId;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExpandableObject {
    Door(DoorId),
    TargetDoor(TargetDoorId),
    DrillPage(DrillPageId),
    Drill(DrillId),
}

#[derive(Clone, Debug)]
pub struct ExpansionDoor {
    pub first_room: RoomId,
    pub second_room: RoomId,
    pub dimension: i32,
    pub section_arr: Vec<MazeSearchElement>,
}

impl ExpansionDoor {
    pub fn other_room(&self, room: RoomId) -> Option<RoomId> {
        if room == self.first_room {
            Some(self.second_room)
        } else if room == self.second_room {
            Some(self.first_room)
        } else {
            None
        }
    }

    pub fn allocate_sections(&mut self, section_count: usize) {
        if self.section_arr.len() != section_count {
            self.section_arr = vec![MazeSearchElement::default(); section_count];
        }
    }

    pub fn reset(&mut self) {
        for section in &mut self.section_arr {
            section.reset();
        }
    }
}

#[derive(Clone, Debug)]
pub struct TargetItemExpansionDoor {
    pub item_id: i32,
    pub tree_entry_no: usize,
    pub room: RoomId,
    pub shape: TileShape,
    pub maze_search_info: MazeSearchElement,
}

impl AutorouteEngine {
    pub fn door_shape(&self, door: DoorId) -> TileShape {
        let door = &self.doors[door];

        self.rooms[door.first_room]
            .shape
            .intersection(&self.rooms[door.second_room].shape)
    }

    pub fn door_id(&self, door: DoorId) -> i32 {
        let door = &self.doors[door];
        let id1 = self.rooms[door.first_room].id();
        let id2 = self.rooms[door.second_room].id();

        id1.min(id2).wrapping_mul(31).wrapping_add(id1.max(id2))
    }

    pub fn complete_other_room(&self, door: DoorId, room: RoomId) -> Option<RoomId> {
        self.doors[door]
            .other_room(room)
            .filter(|&other| self.rooms[other].is_complete())
    }

    pub fn door_section_segments(&mut self, door: DoorId, offset_param: f64) -> Vec<FloatLine> {
        let door_shape = self.door_shape(door);
        let offset = offset_param + f64::from(TRACE_WIDTH_TOLERANCE);

        if door_shape.is_empty() {
            return Vec::new();
        }

        let current = &self.doors[door];
        let (door_line_segment, shrinked_line_segment) = if current.dimension == 1 {
            let Some(segment) = door_shape.diagonal_corner_segment() else {
                return Vec::new();
            };

            (segment, segment.shrink_segment(offset))
        } else if current.dimension == 2
            && self.rooms[current.first_room].is_complete_free()
            && self.rooms[current.second_room].is_complete_free()
        {
            let Some(segment) = self.door_line_segment(door, &door_shape) else {
                return Vec::new();
            };

            if segment.b.distance_square(segment.a) < 4.0 * offset * offset {
                return Vec::new();
            }

            (segment, segment.shrink_segment(offset))
        } else {
            let gravity_point = door_shape.centre_of_gravity();
            let segment = FloatLine::new(gravity_point, gravity_point);

            (segment, segment)
        };

        let max_door_section_width = 10.0 * offset;
        let section_count =
            (door_line_segment.b.distance(door_line_segment.a) / max_door_section_width) as i32 + 1;
        let section_count = section_count.max(0) as usize;
        self.doors[door].allocate_sections(section_count);

        shrinked_line_segment.divide_segment_into_sections(section_count)
    }

    fn door_line_segment(&self, door: DoorId, door_shape: &TileShape) -> Option<FloatLine> {
        let door = &self.doors[door];
        let first_room_shape = &self.rooms[door.first_room].shape;
        let second_room_shape = &self.rooms[door.second_room].shape;
        let mut first_corner: Option<Point> = None;
        let mut second_corner = None;

        for i in 0..door_shape.border_line_count() {
            let current_corner = door_shape.corner(i);

            if first_room_shape.contains_inside(&current_corner)
                || second_room_shape.contains_inside(&current_corner)
            {
                continue;
            }

            match &first_corner {
                None => first_corner = Some(current_corner),
                Some(first) if *first != current_corner => {
                    second_corner = Some(current_corner);

                    break;
                }
                Some(_) => {}
            }
        }

        Some(FloatLine::new(
            first_corner?.to_float(),
            second_corner?.to_float(),
        ))
    }

    pub fn target_door_id(&self, door: TargetDoorId) -> i32 {
        let door = &self.target_doors[door];

        31i32
            .wrapping_mul(door.item_id)
            .wrapping_add(self.rooms[door.room].id())
    }

    pub fn is_start_door(&self, door: TargetDoorId) -> bool {
        self.item_info_pur(self.target_doors[door].item_id)
            .is_some_and(|info| info.start_info)
    }

    pub fn is_destination_door(&self, board: &BasicBoard, door: TargetDoorId) -> bool {
        let item_id = self.target_doors[door].item_id;
        let info = self.item_info_pur(item_id);
        let is_conduction_area = board
            .item(item_id)
            .is_some_and(|item| matches!(item.kind, ItemKind::ConductionArea(_)));

        if is_conduction_area {
            info.is_some_and(|info| info.destination_info)
        } else {
            !info.is_some_and(|info| info.start_info)
        }
    }

    pub fn expandable_shape(&self, object: ExpandableObject) -> TileShape {
        match object {
            ExpandableObject::Door(door) => self.door_shape(door),
            ExpandableObject::TargetDoor(door) => self.target_doors[door].shape.clone(),
            ExpandableObject::DrillPage(page) => {
                TileShape::Box(self.drill_page_array.page(page).shape)
            }
            ExpandableObject::Drill(drill) => self.drills[drill].shape.clone(),
        }
    }

    pub fn expandable_dimension(&self, object: ExpandableObject) -> i32 {
        match object {
            ExpandableObject::Door(door) => self.doors[door].dimension,
            _ => 2,
        }
    }

    pub fn expandable_other_room(&self, object: ExpandableObject, room: RoomId) -> Option<RoomId> {
        match object {
            ExpandableObject::Door(door) => self.complete_other_room(door, room),
            _ => None,
        }
    }

    pub fn expandable_id(&self, object: ExpandableObject) -> i32 {
        match object {
            ExpandableObject::Door(door) => self.door_id(door),
            ExpandableObject::TargetDoor(door) => self.target_door_id(door),
            ExpandableObject::DrillPage(page) => self.drill_page_array.page(page).id(),
            ExpandableObject::Drill(drill) => self.drills[drill].id(),
        }
    }

    pub fn maze_search_element_count(&self, object: ExpandableObject) -> usize {
        match object {
            ExpandableObject::Door(door) => self.doors[door].section_arr.len(),
            ExpandableObject::TargetDoor(_) => 1,
            ExpandableObject::DrillPage(page) => {
                self.drill_page_array.page(page).maze_search_elements.len()
            }
            ExpandableObject::Drill(drill) => self.drills[drill].maze_search_elements.len(),
        }
    }

    pub fn maze_search_element(
        &mut self,
        object: ExpandableObject,
        index: usize,
    ) -> &mut MazeSearchElement {
        match object {
            ExpandableObject::Door(door) => &mut self.doors[door].section_arr[index],
            ExpandableObject::TargetDoor(door) => &mut self.target_doors[door].maze_search_info,
            ExpandableObject::DrillPage(page) => {
                &mut self.drill_page_array.page_mut(page).maze_search_elements[index]
            }
            ExpandableObject::Drill(drill) => &mut self.drills[drill].maze_search_elements[index],
        }
    }

    pub fn reset_expandable(&mut self, object: ExpandableObject) {
        match object {
            ExpandableObject::Door(door) => self.doors[door].reset(),
            ExpandableObject::TargetDoor(door) => self.target_doors[door].maze_search_info.reset(),
            ExpandableObject::DrillPage(page) => self.reset_drill_page(page),
            ExpandableObject::Drill(drill) => self.drills[drill].reset(),
        }
    }
}
