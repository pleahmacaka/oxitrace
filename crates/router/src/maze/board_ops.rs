// ported from: board/facade/RoutingBoard.java, board/facade/BasicBoard.java, board/actions/ForcedViaInserter.java, board/actions/TraceShover.java, board/model/items/Pin.java, rules/HoleSpacing.java, board/searchtree/ShapeSearchTree.java

use std::rc::Rc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::Item;
use oxitrace_geometry::{FloatPoint, LineSegment, Point, Polyline, TileShape};

use crate::connectable::is_connectable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckDrillResult {
    Drillable,
    DrillableWithAttachSmd,
    NotDrillable,
}

#[derive(Clone, Copy, Debug)]
pub struct TraceRule<'a> {
    pub layer: i32,
    pub half_width: i32,
    pub net_numbers: &'a [i32],
    pub clearance_class: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct ShoveDepth {
    pub trace: i32,
    pub via: i32,
    pub spring_over: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct ViaLayerCheck<'a> {
    pub via_radius: f64,
    pub via_clearance_class: i32,
    pub attach_smd_allowed: bool,
    pub room_shape: &'a TileShape,
    pub location: &'a Point,
    pub trace: TraceRule<'a>,
    pub max_shove_trace_recursion_depth: i32,
    pub max_shove_via_recursion_depth: i32,
    pub round_via: bool,
}

pub trait MazeBoardOps {
    fn reduce_trace_shape_at_tie_pin(
        &self,
        board: &mut BasicBoard,
        tree_index: usize,
        tie_pin: i32,
        trace: i32,
    );

    fn check_forced_trace_polyline(
        &self,
        board: &BasicBoard,
        polyline: &Polyline,
        rule: &TraceRule,
        depth: ShoveDepth,
    ) -> bool;

    fn check_trace_segment(
        &self,
        board: &BasicBoard,
        segment: &LineSegment,
        rule: &TraceRule,
        only_not_shovable_obstacles: bool,
    ) -> f64;

    fn trace_shover_check(
        &self,
        board: &BasicBoard,
        segment: &LineSegment,
        shove_to_the_left: bool,
        rule: &TraceRule,
        depth: ShoveDepth,
    ) -> f64;

    fn hole_spacing_clear(&self, board: &BasicBoard, padstack: i32, location: &Point) -> bool;

    fn hole_in_smd_pad(
        &self,
        board: &BasicBoard,
        padstack: i32,
        location: &Point,
        net_numbers: &[i32],
    ) -> bool;

    fn forced_via_check_layer(&self, board: &BasicBoard, check: &ViaLayerCheck)
    -> CheckDrillResult;

    fn pin_trace_neckdown_half_width(&self, board: &BasicBoard, pin: i32, layer: i32) -> i32;

    fn pin_nearest_trace_exit_corner(
        &self,
        board: &BasicBoard,
        pin: i32,
        from: FloatPoint,
        trace_half_width: i32,
        layer: i32,
    ) -> Option<FloatPoint>;
}

pub fn connectable_items(board: &BasicBoard, net_number: i32) -> Vec<Rc<Item>> {
    board
        .items()
        .filter(|item| is_connectable(item) && item.contains_net(net_number))
        .cloned()
        .collect()
}

pub fn pick_conduction_items(board: &BasicBoard, location: &Point, layer: i32) -> Vec<Rc<Item>> {
    board
        .pick_items(location, layer)
        .into_values()
        .filter(|item| item.is_conduction_area())
        .collect()
}
