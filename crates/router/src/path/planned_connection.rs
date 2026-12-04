// ported from: autoroute/path/PlannedConnection.java

use oxitrace_board::items::ItemSet;
use oxitrace_geometry::IntPoint;

use super::found_connection_locator::FoundConnectionLocator;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub corners: Vec<IntPoint>,
    pub layer: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedConnection {
    pub net_number: i32,
    pub start_item_id: i32,
    pub target_item_id: i32,
    pub start_layer: i32,
    pub target_layer: i32,
    pub ripped_item_ids: Vec<i32>,
    pub segments: Vec<Segment>,
}

impl PlannedConnection {
    pub fn from(
        net_number: i32,
        connection: Option<&FoundConnectionLocator>,
        ripped_items: Option<&ItemSet>,
    ) -> Option<PlannedConnection> {
        let connection = connection?;

        Some(PlannedConnection {
            net_number,
            start_item_id: connection.start_item?,
            target_item_id: connection.target_item?,
            start_layer: connection.start_layer,
            target_layer: connection.target_layer,
            ripped_item_ids: ripped_items
                .map(|items| items.values().map(|item| item.id).collect())
                .unwrap_or_default(),
            segments: connection
                .connection_items
                .iter()
                .map(|item| Segment {
                    corners: item.corners.clone(),
                    layer: item.layer,
                })
                .collect(),
        })
    }
}
