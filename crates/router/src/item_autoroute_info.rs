// ported from: autoroute/ItemAutorouteInfo.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_geometry::{IntBox, TileShape};

use crate::drill::DrillId;
use crate::expansion::{ExpansionRoom, RoomId, RoomKind};
use crate::maze::AutorouteEngine;
use crate::path::connection::Connection;

#[derive(Clone, Debug, Default)]
pub struct ItemAutorouteInfo {
    pub start_info: bool,
    pub destination_info: bool,
    pub drill: Option<DrillId>,
    pub precalculated_connection: Option<Arc<Connection>>,
    expansion_rooms: Option<Vec<Option<RoomId>>>,
}

impl ItemAutorouteInfo {
    pub fn expansion_rooms(&self) -> impl Iterator<Item = RoomId> + '_ {
        self.expansion_rooms.iter().flatten().flatten().copied()
    }
}

impl AutorouteEngine {
    pub fn item_info(&mut self, item_id: i32) -> &mut ItemAutorouteInfo {
        self.item_infos.entry(item_id).or_default()
    }

    pub fn item_info_pur(&self, item_id: i32) -> Option<&ItemAutorouteInfo> {
        self.item_infos.get(&item_id)
    }

    pub fn clear_item_info(&mut self, item_id: i32) {
        self.item_infos.remove(&item_id);
    }

    pub fn expansion_room_of(
        &mut self,
        board: &BasicBoard,
        item_id: i32,
        index: usize,
    ) -> Option<RoomId> {
        let item = board.item(item_id)?;
        let tree = self.tree(board);
        let shape_count = tree.tree_shape_count(board, item);
        let info = self.item_infos.entry(item_id).or_default();
        let rooms = info.expansion_rooms.get_or_insert_with(Vec::new);
        rooms.resize(shape_count, None);

        if let Some(room) = *rooms.get(index)? {
            return Some(room);
        }

        let shape = tree
            .tree_shape(board, item, index)
            .unwrap_or(TileShape::Box(IntBox::EMPTY));
        let room = self.rooms.insert(ExpansionRoom {
            shape,
            layer: item.shape_layer(board, index),
            doors: Vec::new(),
            kind: RoomKind::Obstacle {
                item_id,
                index_in_item: index,
                doors_calculated: false,
            },
        });

        if let Some(rooms) = self
            .item_infos
            .get_mut(&item_id)
            .and_then(|info| info.expansion_rooms.as_mut())
        {
            rooms[index] = Some(room);
        }

        Some(room)
    }

    pub fn reset_item_info_doors(&mut self, item_id: i32) {
        let rooms: Vec<RoomId> = self
            .item_infos
            .get(&item_id)
            .map(|info| info.expansion_rooms().collect())
            .unwrap_or_default();

        for room in rooms {
            self.reset_room_doors(room);
        }
    }
}
