// ported from: autoroute/maze/MazeExpansionEngine.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::ItemKind;
use oxitrace_geometry::{FloatLine, Point, TileShape};

use super::autoroute_control::AutorouteControl;
use super::maze_list_element::MazeListElement;
use super::maze_search_engine::{DrillCheck, MazeSearchEngine, middle};
use crate::drill::{DrillId, DrillPageId, ExpansionDrill};
use crate::expansion::ExpandableObject;
use oxitrace_board::actions::forced_pad_router::CheckDrillResult;
use oxitrace_board::actions::forced_via_inserter::{self, ViaLayerCheck};
use oxitrace_board::library::ConvexShape;
use oxitrace_board::optimize::trace_shover::ShoveDepths;
use oxitrace_board::rules::hole_spacing;

impl MazeSearchEngine<'_> {
    pub(super) fn via_drill_info(&mut self, via_id: i32) -> Option<DrillId> {
        if let Some(drill) = self
            .engine
            .item_info_pur(via_id)
            .and_then(|info| info.drill)
        {
            return Some(drill);
        }

        let item = self.board.item(via_id)?.clone();
        let center = item.drill_center_point(self.board)?;
        let first_layer = item.first_layer(self.board);
        let last_layer = item.last_layer(self.board);
        let mut drill = ExpansionDrill::new(
            TileShape::Box(TileShape::from_point(&center)),
            center,
            first_layer,
            last_layer,
        );

        for (i, room) in drill.room_arr.iter_mut().enumerate() {
            *room = self.engine.expansion_room_of(self.board, via_id, i);
        }

        let drill = self.engine.drills.insert(drill);
        self.engine.item_info(via_id).drill = Some(drill);

        Some(drill)
    }

    pub(super) fn expand_to_drill(
        &mut self,
        drill: DrillId,
        from_element: &MazeListElement,
        add_costs: i32,
    ) {
        let Some(from_room) = from_element.next_room else {
            return;
        };
        let ctrl = self.ctrl;
        let layer = self.room_layer(from_room);
        let layer_index = layer as usize;
        let trace_half_width = ctrl.compensated_trace_half_width[layer_index];
        let room_shape_is_thin =
            self.engine.rooms[from_room].shape.min_width() < 2.0 * f64::from(trace_half_width);
        let drill_shape = self.engine.drills[drill].shape.clone();

        if room_shape_is_thin
            && from_element.backtrack_door.is_none_or(|backtrack| {
                !drill_shape.intersects_tile(&self.engine.expandable_shape(backtrack))
            })
        {
            return;
        }

        let shrinked_drill_shape = drill_shape.shrink(ctrl.via_radii[layer_index]);
        let location = self.engine.drills[drill].location.clone();
        let mut compare_corner = middle(&from_element.shape_entry);

        if let (ExpandableObject::DrillPage(_), Some(ExpandableObject::TargetDoor(door))) =
            (from_element.door, from_element.backtrack_door)
        {
            let item_id = self.engine.target_doors[door].item_id;

            if let Some(item) = self.board.item(item_id)
                && let ItemKind::Pin(pin) = &item.kind
                && let Some(exit_corner) = pin.nearest_trace_exit_corner(
                    item,
                    self.board,
                    location.to_float(),
                    trace_half_width,
                    layer,
                )
            {
                compare_corner = exit_corner;
            }
        }

        let nearest_point = shrinked_drill_shape.nearest_point_approx(compare_corner);
        let section_index = (layer - self.engine.drills[drill].first_layer) as usize;
        let cost = ctrl.trace_costs[layer_index];
        let mut expansion_value = from_element.expansion_value
            + f64::from(add_costs)
            + nearest_point.weighted_distance(compare_corner, cost.horizontal, cost.vertical);
        let backtrack = if let ExpandableObject::DrillPage(_) = from_element.door {
            (
                from_element.backtrack_door,
                from_element.section_no_of_backtrack_door,
            )
        } else {
            expansion_value += ctrl.min_normal_via_cost;

            (Some(from_element.door), from_element.section_no_of_door)
        };
        let sorting_value = expansion_value
            + self
                .destination_distance
                .calculate_with_prepaid_via(nearest_point, layer);
        let new_element = MazeListElement {
            backtrack_door: backtrack.0,
            section_no_of_backtrack_door: backtrack.1,
            expansion_value,
            sorting_value,
            room_ripped: from_element.room_ripped,
            ..self.new_element(
                ExpandableObject::Drill(drill),
                section_index,
                None,
                FloatLine::new(nearest_point, nearest_point),
            )
        };
        self.add_element(new_element);
    }

    pub(super) fn expand_to_drill_page(
        &mut self,
        page: DrillPageId,
        from_element: &MazeListElement,
    ) {
        let Some(from_room) = from_element.next_room else {
            return;
        };
        let ctrl = self.ctrl;
        let layer = self.room_layer(from_room);
        let from_middle = middle(&from_element.shape_entry);
        let nearest_point = self
            .engine
            .drill_page_array
            .page(page)
            .shape
            .nearest_point(from_middle);
        let cost = ctrl.trace_costs[layer as usize];
        let expansion_value = from_element.expansion_value + ctrl.min_normal_via_cost;
        let sorting_value = expansion_value
            + nearest_point.weighted_distance(from_middle, cost.horizontal, cost.vertical)
            + self
                .destination_distance
                .calculate_with_prepaid_via(nearest_point, layer);
        let new_element = MazeListElement {
            backtrack_door: Some(from_element.door),
            section_no_of_backtrack_door: from_element.section_no_of_door,
            expansion_value,
            sorting_value,
            room_ripped: from_element.room_ripped,
            ..self.new_element(
                ExpandableObject::DrillPage(page),
                layer as usize,
                from_element.next_room,
                from_element.shape_entry,
            )
        };
        self.add_element(new_element);
    }

    pub(super) fn expand_to_drills_of_page(&mut self, from_element: &MazeListElement) {
        let ExpandableObject::DrillPage(page) = from_element.door else {
            return;
        };
        let from_room_layer = from_element.section_no_of_door as i32;
        let drills = self.engine.page_drills(
            self.board,
            page,
            self.ctrl.attach_smd_allowed,
            self.ctrl.centre_of_gravity_via_candidate,
        );

        for current_drill in drills {
            let drill = &self.engine.drills[current_drill];
            let Ok(section_index) = usize::try_from(from_room_layer - drill.first_layer) else {
                continue;
            };

            if section_index >= drill.room_arr.len()
                || drill.room_arr[section_index] != from_element.next_room
                || drill.maze_search_elements[section_index].is_occupied
            {
                continue;
            }

            self.expand_to_drill(current_drill, from_element, 0);
        }
    }

    pub(super) fn expand_to_other_layers(&mut self, list_element: &MazeListElement) {
        let ExpandableObject::Drill(drill_id) = list_element.door else {
            return;
        };
        let ctrl = self.ctrl;
        let drill = &self.engine.drills[drill_id];
        let drill_first_layer = drill.first_layer;
        let drill_last_layer = drill.last_layer;
        let from_layer = drill_first_layer + list_element.section_no_of_door as i32;
        let mut smd_attached_on_component_side = false;
        let mut smd_attached_on_solder_side = false;
        let via_lower_bound;
        let via_upper_bound;
        let room_ripped;
        let obstacle = drill.room_arr[list_element.section_no_of_door]
            .and_then(|room| self.engine.rooms[room].obstacle_item());

        if let Some((obstacle_item, _)) = obstacle {
            if !ctrl.ripup_allowed {
                return;
            }

            let Some(item) = self.board.item(obstacle_item) else {
                return;
            };
            let ItemKind::Via(via) = &item.kind else {
                return;
            };

            if item
                .net_numbers
                .iter()
                .any(|net| ctrl.nets_not_to_rip.contains(net))
            {
                return;
            }

            let rules = &self.board.rules;

            if !rules
                .via_rules
                .get(ctrl.via_rule)
                .contains_padstack(via.padstack_id, &rules.via_infos)
                || item.clearance_class as i32 != ctrl.via_clearance_class
            {
                return;
            }

            let Some(padstack) = self
                .board
                .library
                .padstacks
                .as_ref()
                .and_then(|padstacks| padstacks.get(via.padstack_id))
            else {
                return;
            };
            via_lower_bound = padstack.from_layer();
            via_upper_bound = padstack.to_layer();
            room_ripped = true;
        } else {
            let net_numbers = [ctrl.net_number];
            room_ripped = false;
            let via_lower_limit = drill_first_layer.max(ctrl.via_lower_bound);
            let via_upper_limit = drill_last_layer.min(ctrl.via_upper_bound);
            let mut current_layer = from_layer;

            let lower = loop {
                match self.check_drill_layer(drill_id, current_layer, &net_numbers) {
                    CheckDrillResult::NotDrillable => break current_layer + 1,
                    CheckDrillResult::DrillableWithAttachSmd => {
                        if current_layer == 0 {
                            smd_attached_on_component_side = true;
                        } else if current_layer == ctrl.layer_count as i32 - 1 {
                            smd_attached_on_solder_side = true;
                        }
                    }
                    CheckDrillResult::Drillable => {}
                }

                if current_layer <= via_lower_limit {
                    break via_lower_limit;
                }

                current_layer -= 1;
            };
            self.via_expansion_attempts += 1;

            if lower > drill_first_layer {
                return;
            }

            current_layer = from_layer + 1;
            let upper = loop {
                if current_layer > via_upper_limit {
                    break via_upper_limit;
                }

                match self.check_drill_layer(drill_id, current_layer, &net_numbers) {
                    CheckDrillResult::NotDrillable => break current_layer - 1,
                    CheckDrillResult::DrillableWithAttachSmd
                        if current_layer == ctrl.layer_count as i32 - 1 =>
                    {
                        smd_attached_on_solder_side = true;
                    }
                    _ => {}
                }

                current_layer += 1;
            };

            if upper < drill_last_layer {
                return;
            }

            via_lower_bound = lower;
            via_upper_bound = upper;
        }

        let shape_entry_middle = middle(&list_element.shape_entry);

        for to_layer in via_lower_bound..=via_upper_bound {
            if to_layer == from_layer {
                continue;
            }

            let current_first_layer = to_layer.min(from_layer);
            let current_last_layer = to_layer.max(from_layer);
            let mask_found = ctrl.via_infos.iter().any(|via| {
                let attach_conflict = via.from_layer == 0 && smd_attached_on_component_side
                    || via.to_layer == ctrl.layer_count as i32 - 1 && smd_attached_on_solder_side;

                current_first_layer >= via.from_layer
                    && current_last_layer <= via.to_layer
                    && via.from_layer >= via_lower_bound
                    && via.to_layer <= via_upper_bound
                    && (!attach_conflict || via.attach_smd_allowed)
            });

            if !mask_found {
                continue;
            }

            let current_room_index = (to_layer - drill_first_layer) as usize;

            if self.engine.drills[drill_id].maze_search_elements[current_room_index].is_occupied {
                continue;
            }

            let expansion_value = list_element.expansion_value
                + f64::from(ctrl.add_via_costs[from_layer as usize].to_layer[to_layer as usize]);
            let new_element = MazeListElement {
                backtrack_door: Some(ExpandableObject::Drill(drill_id)),
                section_no_of_backtrack_door: list_element.section_no_of_door,
                expansion_value,
                sorting_value: expansion_value
                    + self
                        .destination_distance
                        .calculate(shape_entry_middle, to_layer),
                room_ripped,
                ..self.new_element(
                    ExpandableObject::Drill(drill_id),
                    current_room_index,
                    self.engine.drills[drill_id].room_arr[current_room_index],
                    list_element.shape_entry,
                )
            };

            if self.add_element(new_element) {
                self.via_expansion_successes += 1;
            }
        }
    }

    fn check_drill_layer(
        &mut self,
        drill_id: DrillId,
        layer: i32,
        net_numbers: &[i32],
    ) -> CheckDrillResult {
        let drill = &self.engine.drills[drill_id];
        let Some(room) = drill.room_arr[(layer - drill.first_layer) as usize] else {
            return CheckDrillResult::NotDrillable;
        };
        let shape = &self.engine.rooms[room].shape;

        if let Some(cached) = self.drill_checks.get(&(drill_id, layer))
            && cached.shape == *shape
        {
            let result = cached.result;
            let ids = cached.ids;

            for _ in 0..ids {
                self.board.id_generator.new_id();
            }

            if let Some(obstacle) = cached.failing_obstacle.clone() {
                self.board.set_shove_failing_obstacle(obstacle);
            }

            return result;
        }

        let writes = self.board.shove_failing_obstacle_writes;
        let first_id = self.board.id_generator.max_generated_id();
        let result = check_layer_with_any_matching_via(
            self.board,
            self.ctrl,
            &drill.location,
            layer,
            shape,
            net_numbers,
        );
        let ids = self.board.id_generator.max_generated_id() - first_id;
        let failing_obstacle = (self.board.shove_failing_obstacle_writes != writes)
            .then(|| self.board.shove_failing_obstacle.clone());
        self.drill_checks.insert(
            (drill_id, layer),
            DrillCheck {
                shape: shape.clone(),
                result,
                failing_obstacle,
                ids,
            },
        );

        result
    }
}

fn check_layer_with_any_matching_via(
    board: &mut BasicBoard,
    ctrl: &AutorouteControl,
    location: &Point,
    layer: i32,
    room_shape: &TileShape,
    net_numbers: &[i32],
) -> CheckDrillResult {
    let via_count = board.rules.via_rules.get(ctrl.via_rule).vias().len();
    let mut drillable_with_attach_smd = false;

    for index in 0..via_count {
        let rules = &board.rules;
        let via_info = rules
            .via_infos
            .get(rules.via_rules.get(ctrl.via_rule).vias()[index]);
        let Some(padstack) = board
            .library
            .padstacks
            .as_ref()
            .and_then(|padstacks| padstacks.get(via_info.padstack()))
        else {
            continue;
        };

        if layer < padstack.from_layer() || layer > padstack.to_layer() {
            continue;
        }

        if !hole_spacing::clear(board, padstack, location, None, None) {
            continue;
        }

        let via_hole_allowed = !ctrl.via_touching_pad
            || ctrl.via_in_pad
            || via_info.attach_smd_allowed()
            || !forced_via_inserter::hole_in_smd_pad(board, padstack, location, net_numbers);

        if !via_hole_allowed {
            continue;
        }

        let via_shape = padstack.shape(layer);
        let via_radius = via_shape.map_or(0.0, |shape| 0.5 * shape.max_width());
        let circular_copper = matches!(via_shape, Some(ConvexShape::Circle(_)));
        let clearance_class = via_info.clearance_class_index();
        let attach_smd_allowed = ctrl.via_attach_allowed(via_info.attach_smd_allowed());
        let trace_half_width = ctrl.trace_half_width[layer as usize];
        let check = ViaLayerCheck {
            via_radius: via_radius.max(f64::from(trace_half_width)),
            clearance_class,
            attach_smd_allowed,
            room_shape,
            location,
            trace_half_width,
            trace_clearance_class: ctrl.trace_clearance_class_index,
            circular_copper,
        };
        let depths = ShoveDepths::new(ctrl.max_shove_trace_recursion_depth, 0);

        match forced_via_inserter::check_layer(board, check, layer, net_numbers, depths) {
            CheckDrillResult::Drillable => return CheckDrillResult::Drillable,
            CheckDrillResult::DrillableWithAttachSmd => drillable_with_attach_smd = true,
            CheckDrillResult::NotDrillable => {}
        }
    }

    if drillable_with_attach_smd {
        CheckDrillResult::DrillableWithAttachSmd
    } else {
        CheckDrillResult::NotDrillable
    }
}
