// ported from: autoroute/drill/ExpansionDrill.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_geometry::{Point, TileShape};
use slotmap::new_key_type;

use crate::expansion::RoomId;
use crate::maze::{AutorouteEngine, MazeSearchElement};

new_key_type! {
    pub struct DrillId;
}

#[derive(Clone, Debug)]
pub struct ExpansionDrill {
    pub shape: TileShape,
    pub location: Point,
    pub first_layer: i32,
    pub last_layer: i32,
    pub room_arr: Vec<Option<RoomId>>,
    pub maze_search_elements: Vec<MazeSearchElement>,
}

impl ExpansionDrill {
    pub fn new(shape: TileShape, location: Point, first_layer: i32, last_layer: i32) -> Self {
        let layer_count = (last_layer - first_layer + 1).max(0) as usize;

        ExpansionDrill {
            shape,
            location,
            first_layer,
            last_layer,
            room_arr: vec![None; layer_count],
            maze_search_elements: vec![MazeSearchElement::default(); layer_count],
        }
    }

    pub fn reset(&mut self) {
        for element in &mut self.maze_search_elements {
            element.reset();
        }
    }

    pub fn id(&self) -> i32 {
        let location_id = match &self.location {
            Point::Int(p) => p.id(),
            other => other.to_float().round().id(),
        };

        31i32
            .wrapping_mul(
                31i32
                    .wrapping_mul(location_id)
                    .wrapping_add(self.first_layer),
            )
            .wrapping_add(self.last_layer)
    }
}

impl AutorouteEngine {
    pub fn calculate_expansion_rooms(
        &mut self,
        board: &mut BasicBoard,
        drill: &mut ExpansionDrill,
    ) -> bool {
        let search_shape = TileShape::Box(TileShape::from_point(&drill.location));
        let mut overlaps: Vec<i32> = self
            .tree(board)
            .overlapping_hits(board, &search_shape, -1, &[], false)
            .into_iter()
            .filter_map(|hit| hit.object.room_id())
            .collect();
        overlaps.sort_unstable_by(|a, b| b.cmp(a));
        overlaps.dedup();
        let mut overlap_rooms: Vec<RoomId> = overlaps
            .into_iter()
            .filter_map(|id| self.room_by_tree_id.get(&id).copied())
            .collect();

        for layer in drill.first_layer..=drill.last_layer {
            let found = overlap_rooms
                .iter()
                .position(|&room| self.rooms[room].layer == layer)
                .map(|index| overlap_rooms.remove(index));
            let found_room = match found {
                Some(room) => room,
                None => {
                    let new_rooms = self.complete_room_input(board, None, layer, &search_shape);
                    let [room] = new_rooms.as_slice() else {
                        return false;
                    };

                    *room
                }
            };
            drill.room_arr[(layer - drill.first_layer) as usize] = Some(found_room);
        }

        true
    }
}
