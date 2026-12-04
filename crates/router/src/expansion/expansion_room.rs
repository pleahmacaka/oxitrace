// ported from: autoroute/expansion/ExpansionRoom.java, autoroute/expansion/CompleteExpansionRoom.java, autoroute/expansion/FreeSpaceExpansionRoom.java, autoroute/expansion/IncompleteFreeSpaceExpansionRoom.java, autoroute/expansion/CompleteFreeSpaceExpansionRoom.java, autoroute/expansion/ObstacleExpansionRoom.java

use oxitrace_board::searchtree::TreeObject;
use oxitrace_geometry::TileShape;
use slotmap::new_key_type;

use super::expansion_door::{DoorId, TargetDoorId};

new_key_type! {
    pub struct RoomId;
}

#[derive(Clone, Debug)]
pub enum RoomKind {
    Incomplete {
        contained_shape: TileShape,
    },
    CompleteFree {
        id: i32,
        target_doors: Vec<TargetDoorId>,
        net_dependent: bool,
    },
    Obstacle {
        item_id: i32,
        index_in_item: usize,
        doors_calculated: bool,
    },
}

#[derive(Clone, Debug)]
pub struct ExpansionRoom {
    pub shape: TileShape,
    pub layer: i32,
    pub doors: Vec<DoorId>,
    pub kind: RoomKind,
}

impl ExpansionRoom {
    pub fn id(&self) -> i32 {
        match &self.kind {
            RoomKind::Incomplete { .. } => {
                31i32.wrapping_mul(self.shape.id()).wrapping_add(self.layer)
            }
            RoomKind::CompleteFree { id, .. } => *id,
            RoomKind::Obstacle {
                item_id,
                index_in_item,
                ..
            } => (item_id << 10) | *index_in_item as i32,
        }
    }

    pub fn is_complete(&self) -> bool {
        !matches!(self.kind, RoomKind::Incomplete { .. })
    }

    pub fn is_incomplete(&self) -> bool {
        matches!(self.kind, RoomKind::Incomplete { .. })
    }

    pub fn is_complete_free(&self) -> bool {
        matches!(self.kind, RoomKind::CompleteFree { .. })
    }

    pub fn is_obstacle(&self) -> bool {
        matches!(self.kind, RoomKind::Obstacle { .. })
    }

    pub fn contained_shape(&self) -> Option<&TileShape> {
        match &self.kind {
            RoomKind::Incomplete { contained_shape } => Some(contained_shape),
            _ => None,
        }
    }

    pub fn object(&self) -> Option<TreeObject> {
        match &self.kind {
            RoomKind::Incomplete { .. } => None,
            RoomKind::CompleteFree { id, .. } => Some(TreeObject::room(*id)),
            RoomKind::Obstacle { item_id, .. } => Some(TreeObject::item(*item_id)),
        }
    }

    pub fn obstacle_item(&self) -> Option<(i32, usize)> {
        match &self.kind {
            RoomKind::Obstacle {
                item_id,
                index_in_item,
                ..
            } => Some((*item_id, *index_in_item)),
            _ => None,
        }
    }

    pub fn target_doors(&self) -> &[TargetDoorId] {
        match &self.kind {
            RoomKind::CompleteFree { target_doors, .. } => target_doors,
            _ => &[],
        }
    }

    pub fn is_net_dependent(&self) -> bool {
        matches!(
            self.kind,
            RoomKind::CompleteFree {
                net_dependent: true,
                ..
            }
        )
    }

    pub fn set_net_dependent(&mut self) {
        if let RoomKind::CompleteFree { net_dependent, .. } = &mut self.kind {
            *net_dependent = true;
        }
    }

    pub fn remove_door(&mut self, door: DoorId) -> bool {
        match self.doors.iter().position(|&d| d == door) {
            Some(index) => {
                self.doors.remove(index);

                true
            }
            None => false,
        }
    }
}
