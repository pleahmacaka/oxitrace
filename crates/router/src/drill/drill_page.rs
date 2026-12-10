// ported from: autoroute/drill/DrillPage.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{ItemKind, Pin};
use oxitrace_geometry::{IntBox, Point, PolylineArea, PolylineShape, PolylineShapeOps, TileShape};

use super::expansion_drill::{DrillId, ExpansionDrill};
use crate::connectable::is_drillable;
use crate::maze::{AutorouteEngine, MazeSearchElement};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DrillPageId {
    pub row: usize,
    pub column: usize,
}

#[derive(Clone, Debug)]
pub struct DrillPage {
    pub shape: IntBox,
    pub maze_search_elements: Vec<MazeSearchElement>,
    drills: Option<Vec<DrillId>>,
    net_number: i32,
    attach_smd_cached: bool,
    centre_of_gravity_candidate_cached: bool,
}

impl DrillPage {
    pub fn new(shape: IntBox, layer_count: i32) -> DrillPage {
        DrillPage {
            shape,
            maze_search_elements: vec![MazeSearchElement::default(); layer_count.max(0) as usize],
            drills: None,
            net_number: -1,
            attach_smd_cached: false,
            centre_of_gravity_candidate_cached: false,
        }
    }

    pub fn id(&self) -> i32 {
        31i32
            .wrapping_mul(self.shape.id())
            .wrapping_add(self.net_number)
    }

    pub fn cached_drills(&self) -> Option<&[DrillId]> {
        self.drills.as_deref()
    }
}

fn pin_center_in_drill(drill_shape: &TileShape, layer: i32, board: &BasicBoard) -> Option<Point> {
    let mut result = None;

    for item in board.overlapping_objects(drill_shape, layer).values() {
        let ItemKind::Pin(pin) = &item.kind else {
            continue;
        };
        let Some(center) = pin.center(item, board).map(Point::Int) else {
            continue;
        };

        if Pin::drill_allowed(item, board) && drill_shape.contains_inside(&center) {
            result = Some(center);
        }
    }

    result
}

impl AutorouteEngine {
    pub fn invalidate_drill_page(&mut self, page: DrillPageId) {
        if let Some(drills) = self.drill_page_array.page_mut(page).drills.take() {
            for drill in drills {
                self.drills.remove(drill);
            }
        }
    }

    pub fn reset_drill_page(&mut self, page: DrillPageId) {
        let current = self.drill_page_array.page_mut(page);

        for element in &mut current.maze_search_elements {
            element.reset();
        }

        if let Some(drills) = &current.drills {
            for &drill in drills {
                if let Some(drill) = self.drills.get_mut(drill) {
                    drill.reset();
                }
            }
        }
    }

    pub fn page_drills(
        &mut self,
        board: &mut BasicBoard,
        page: DrillPageId,
        attach_smd: bool,
        centre_of_gravity_candidate: bool,
    ) -> Vec<DrillId> {
        let net_number = self.net_number();
        let current = self.drill_page_array.page(page);

        if let Some(drills) = &current.drills
            && current.net_number == net_number
            && current.attach_smd_cached == attach_smd
            && current.centre_of_gravity_candidate_cached == centre_of_gravity_candidate
        {
            return drills.clone();
        }

        self.invalidate_drill_page(page);
        let current = self.drill_page_array.page_mut(page);
        current.net_number = net_number;
        current.attach_smd_cached = attach_smd;
        current.centre_of_gravity_candidate_cached = centre_of_gravity_candidate;
        current.drills = Some(Vec::new());
        let page_shape = current.shape;
        let page_tile = TileShape::Box(page_shape);
        let net = board.rules.nets.get(net_number);
        let plane_net = net.is_some_and(|n| n.contains_plane());
        let mut plane_pins = Vec::new();
        let mut cutout_shapes = Vec::new();
        let mut prev_obstacle_shape = TileShape::Box(IntBox::EMPTY);
        let tree = self.tree(board);

        for hit in tree.overlapping_hits(board, &page_tile, -1, &[], true) {
            let Some(item) = hit.object.item_id().and_then(|id| board.item(id)) else {
                continue;
            };

            if plane_net
                && matches!(item.kind, ItemKind::Pin(_))
                && item.first_layer(board) == item.last_layer(board)
                && item.contains_net(net_number)
                && !plane_pins.contains(&item.id)
            {
                plane_pins.push(item.id);
            }

            if is_drillable(board, item, net_number) {
                continue;
            }

            if matches!(item.kind, ItemKind::Pin(_))
                && attach_smd
                && Pin::drill_allowed(item, board)
                && item.contains_net(net_number)
                && !board.plane_escape_obstacles.contains(&item.id)
            {
                continue;
            }

            let Some(obstacle_shape) = tree.tree_shape(board, item, hit.shape_index) else {
                continue;
            };

            if !prev_obstacle_shape.contains_tile(&obstacle_shape) {
                let cutout = obstacle_shape.intersection(&page_tile);

                if cutout.dimension() == 2 {
                    cutout_shapes.push(PolylineShape::Tile(cutout));
                }
            }

            prev_obstacle_shape = obstacle_shape;
        }

        let shape_with_holes = PolylineArea::new(PolylineShape::Tile(page_tile), cutout_shapes);
        let Some(drill_shapes) = shape_with_holes
            .split_to_convex()
            .map(<[TileShape]>::to_vec)
        else {
            return Vec::new();
        };
        let drill_first_layer = 0;
        let drill_last_layer = board.layer_count() - 1;
        let mut result = Vec::new();

        for drill_shape in drill_shapes {
            let pin_center = if attach_smd {
                pin_center_in_drill(&drill_shape, drill_first_layer, board)
                    .or_else(|| pin_center_in_drill(&drill_shape, drill_last_layer, board))
            } else {
                None
            };
            let location = pin_center
                .clone()
                .unwrap_or_else(|| Point::Int(drill_shape.centre_of_gravity().round()));
            let mut drill = ExpansionDrill::new(
                drill_shape.clone(),
                location,
                drill_first_layer,
                drill_last_layer,
            );

            if self.calculate_expansion_rooms(board, &mut drill) {
                result.push(self.drills.insert(drill));
            }

            self.add_plane_pin_candidates(board, &drill_shape, &plane_pins, &mut result);

            if centre_of_gravity_candidate && let Some(pin_center) = pin_center {
                let centre_of_gravity = Point::Int(drill_shape.centre_of_gravity().round());

                if centre_of_gravity != pin_center {
                    let mut drill = ExpansionDrill::new(
                        drill_shape.clone(),
                        centre_of_gravity,
                        drill_first_layer,
                        drill_last_layer,
                    );

                    if self.calculate_expansion_rooms(board, &mut drill) {
                        result.push(self.drills.insert(drill));
                    }
                }
            }
        }

        self.drill_page_array.page_mut(page).drills = Some(result.clone());

        result
    }

    fn add_plane_pin_candidates(
        &mut self,
        board: &mut BasicBoard,
        drill_shape: &TileShape,
        plane_pins: &[i32],
        result: &mut Vec<DrillId>,
    ) {
        if plane_pins.is_empty() {
            return;
        }

        let rules = &board.rules;
        let Some(net) = rules.nets.get(self.net_number()) else {
            return;
        };
        let Some(via_rule) = rules.net_classes.get(net.net_class()).via_rule() else {
            return;
        };
        let via_rule = rules.via_rules.get(via_rule);

        if via_rule.via_count() == 0 {
            return;
        }

        let via_info = rules.via_infos.get(via_rule.via(0));
        let Some(via_shape) = board
            .library
            .padstacks
            .as_ref()
            .and_then(|p| p.get(via_info.padstack()))
            .and_then(|p| p.shape(0))
        else {
            return;
        };
        let inner = drill_shape.shrink(0.5 * via_shape.max_width());

        if inner.is_empty() {
            return;
        }

        let layer_count = board.layer_count();
        let centers: Vec<Point> = plane_pins
            .iter()
            .filter_map(|&id| {
                let item = board.item(id)?;
                let ItemKind::Pin(pin) = &item.kind else {
                    return None;
                };

                pin.center(item, board).map(Point::Int)
            })
            .collect();

        for center in centers {
            let location = Point::Int(inner.nearest_point_approx(center.to_float()).round());

            if !drill_shape.contains(&location) {
                continue;
            }

            let mut drill = ExpansionDrill::new(drill_shape.clone(), location, 0, layer_count - 1);

            if self.calculate_expansion_rooms(board, &mut drill) {
                result.push(self.drills.insert(drill));
            }
        }
    }
}
