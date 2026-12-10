// ported from: gui/interactive/MoveItemState.java, board/actions/ComponentItemTransform.java

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use oxitrace_geometry::{IntPoint, IntVector, Point, Polyline, Vector};

use crate::actions::interactive_route::{Route, RouteSettings};
use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind};
use crate::structure::FixedState;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    AddTrace {
        net: i32,
        points: Vec<IntPoint>,
        layer: i32,
        width: i32,
    },
    RouteSegment {
        from: IntPoint,
        to: IntPoint,
        layer: i32,
    },
    InsertVia {
        at: IntPoint,
        from_layer: i32,
        to_layer: i32,
    },
    DeleteItems {
        ids: Vec<i32>,
    },
    MoveComponent {
        component: i32,
        to: IntPoint,
        rotation: f64,
        flip: bool,
    },
    SwapPins {
        first: i32,
        second: i32,
    },
    Undo,
    Redo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    UnknownNet(i32),
    UnknownLayer(i32),
    UnknownComponent(i32),
    InvalidTrace,
    NothingToRoute,
    RouteBlocked,
    ViaBlocked,
    ComponentFixed,
    ComponentConnected,
    MoveBlocked,
    NothingToUndo,
    NothingToRedo,
    PinsNotSwappable,
    PinConnected,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::UnknownNet(net) => write!(f, "unknown net {net}"),
            CommandError::UnknownLayer(layer) => write!(f, "unknown layer {layer}"),
            CommandError::UnknownComponent(id) => write!(f, "unknown component {id}"),
            CommandError::InvalidTrace => write!(f, "a trace needs two distinct points"),
            CommandError::NothingToRoute => write!(f, "no routable item at the start point"),
            CommandError::RouteBlocked => write!(f, "the route is blocked by obstacles"),
            CommandError::ViaBlocked => write!(f, "no via fits at this point"),
            CommandError::ComponentFixed => write!(f, "the component is fixed"),
            CommandError::ComponentConnected => {
                write!(
                    f,
                    "the component is routed to other components; unroute it first"
                )
            }
            CommandError::MoveBlocked => write!(f, "the move causes clearance violations"),
            CommandError::NothingToUndo => write!(f, "nothing to undo"),
            CommandError::NothingToRedo => write!(f, "nothing to redo"),
            CommandError::PinsNotSwappable => write!(f, "the pins are not swappable"),
            CommandError::PinConnected => {
                write!(f, "a pin is already connected to its current net")
            }
        }
    }
}

impl std::error::Error for CommandError {}

#[derive(Clone, Default)]
pub struct ItemSnapshot {
    items: BTreeMap<i32, Arc<Item>>,
}

impl ItemSnapshot {
    pub fn of(board: &BasicBoard) -> ItemSnapshot {
        ItemSnapshot {
            items: board.items().map(|i| (i.id, Arc::clone(i))).collect(),
        }
    }

    pub fn items(&self) -> impl Iterator<Item = &Arc<Item>> {
        self.items.values()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct BoardDiff {
    pub added: Vec<Arc<Item>>,
    pub removed: Vec<i32>,
    pub changed: Vec<Arc<Item>>,
}

impl BoardDiff {
    pub fn between(before: &ItemSnapshot, after: &ItemSnapshot) -> BoardDiff {
        let mut diff = BoardDiff::default();

        for (id, item) in &after.items {
            match before.items.get(id) {
                None => diff.added.push(Arc::clone(item)),
                Some(old) if !Arc::ptr_eq(old, item) => {
                    diff.changed.push(Arc::clone(item));
                }
                Some(_) => {}
            }
        }

        diff.removed = before
            .items
            .keys()
            .filter(|id| !after.items.contains_key(id))
            .copied()
            .collect();

        diff
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RouteProgress {
    pub end: IntPoint,
    pub layer: i32,
    pub completed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Applied {
    pub diff: BoardDiff,
    pub route: Option<RouteProgress>,
}

impl Command {
    pub fn apply(&self, board: &mut BasicBoard) -> Result<Applied, CommandError> {
        let before = ItemSnapshot::of(board);
        let mut route = None;

        match self {
            Command::Undo => {
                if !board.undo(None) {
                    return Err(CommandError::NothingToUndo);
                }
            }
            Command::Redo => {
                if !board.redo(None) {
                    return Err(CommandError::NothingToRedo);
                }
            }
            edit => {
                edit.validate(board)?;
                board.generate_snapshot();

                match edit.edit(board) {
                    Ok(progress) => route = progress,
                    Err(e) => {
                        board.undo(None);

                        return Err(e);
                    }
                }
            }
        }

        Ok(Applied {
            diff: BoardDiff::between(&before, &ItemSnapshot::of(board)),
            route,
        })
    }

    fn validate(&self, board: &BasicBoard) -> Result<(), CommandError> {
        let check_layer = |layer: i32| {
            if layer < 0 || layer >= board.layer_count() {
                Err(CommandError::UnknownLayer(layer))
            } else {
                Ok(())
            }
        };

        match self {
            Command::AddTrace {
                net, points, layer, ..
            } => {
                if board.rules.nets.get(*net).is_none() {
                    return Err(CommandError::UnknownNet(*net));
                }

                check_layer(*layer)?;

                let distinct = points.windows(2).any(|w| w[0] != w[1]);

                if !distinct {
                    return Err(CommandError::InvalidTrace);
                }
            }
            Command::RouteSegment { layer, .. } => check_layer(*layer)?,
            Command::InsertVia {
                from_layer,
                to_layer,
                ..
            } => {
                check_layer(*from_layer)?;
                check_layer(*to_layer)?;
            }
            Command::MoveComponent { component, .. } => {
                let known = *component >= 1 && (*component as usize) <= board.components.count();

                if !known || board.components.get(*component).location().is_none() {
                    return Err(CommandError::UnknownComponent(*component));
                }
            }
            Command::DeleteItems { .. }
            | Command::SwapPins { .. }
            | Command::Undo
            | Command::Redo => {}
        }

        Ok(())
    }

    fn edit(&self, board: &mut BasicBoard) -> Result<Option<RouteProgress>, CommandError> {
        match self {
            Command::AddTrace {
                net,
                points,
                layer,
                width,
            } => {
                let corners: Vec<Point> = points.iter().map(|p| Point::Int(*p)).collect();
                let Ok(polyline) = Polyline::from_corners(&corners) else {
                    return Err(CommandError::InvalidTrace);
                };
                let half_width = if *width > 0 {
                    width / 2
                } else {
                    board.rules.trace_half_width(*net, *layer)
                };
                let class = board
                    .rules
                    .nets
                    .get(*net)
                    .map(|n| board.rules.net_classes.get(n.net_class()))
                    .map_or(1, |c| c.trace_clearance_class());

                board.insert_trace(
                    polyline,
                    *layer,
                    half_width,
                    &[*net],
                    class.max(0) as usize,
                    FixedState::Unfixed,
                );
            }
            Command::RouteSegment { from, to, layer } => {
                return route_segment(board, *from, *to, *layer).map(Some);
            }
            Command::InsertVia {
                at,
                from_layer,
                to_layer,
            } => return insert_via(board, *at, *from_layer, *to_layer).map(Some),
            Command::DeleteItems { ids } => {
                for &id in ids {
                    let deletable = board
                        .item(id)
                        .is_some_and(|i| !i.is_user_fixed() && !i.is_deletion_forbidden(board));

                    if deletable {
                        board.remove_item(id);
                    }
                }
            }
            Command::MoveComponent {
                component,
                to,
                rotation,
                flip,
            } => move_component(board, *component, *to, *rotation, *flip)?,
            Command::SwapPins { first, second } => board.swap_pins(*first, *second)?,
            Command::Undo | Command::Redo => {}
        }

        Ok(None)
    }
}

fn progress(route: &Route, completed: bool) -> RouteProgress {
    RouteProgress {
        end: route.last_corner().to_float().round(),
        layer: route.layer(),
        completed,
    }
}

fn route_segment(
    board: &mut BasicBoard,
    from: IntPoint,
    to: IntPoint,
    layer: i32,
) -> Result<RouteProgress, CommandError> {
    let mut route = Route::start(board, from.to_float(), layer, RouteSettings::default())
        .ok_or(CommandError::NothingToRoute)?;
    let start = route.last_corner().clone();
    let completed = route.next_corner(board, to.to_float());

    if !completed && *route.last_corner() == start {
        return Err(CommandError::RouteBlocked);
    }

    Ok(progress(&route, completed))
}

fn insert_via(
    board: &mut BasicBoard,
    at: IntPoint,
    from_layer: i32,
    to_layer: i32,
) -> Result<RouteProgress, CommandError> {
    let mut route = Route::start(board, at.to_float(), from_layer, RouteSettings::default())
        .ok_or(CommandError::NothingToRoute)?;

    if !route.change_layer(board, to_layer) || route.layer() != to_layer {
        return Err(CommandError::ViaBlocked);
    }

    Ok(progress(&route, false))
}

#[derive(Clone, Copy)]
enum Transform {
    Translate(IntVector),
    Turn(i32, IntPoint),
    Rotate(f64, IntPoint),
    Mirror(IntPoint),
}

fn move_group(board: &BasicBoard, component: i32) -> Result<Vec<i32>, CommandError> {
    if board.components.get(component).position_fixed {
        return Err(CommandError::ComponentFixed);
    }

    let mut group = BTreeSet::new();

    for item in board.items().filter(|i| i.component_id == component) {
        if item.is_user_fixed() {
            return Err(CommandError::ComponentFixed);
        }

        group.insert(item.id);

        for contact in item.connected_set(board, -1).values() {
            if contact.is_conduction_area() {
                continue;
            }

            if contact.is_user_fixed() {
                return Err(CommandError::ComponentFixed);
            }

            if contact.component_id != 0 && contact.component_id != component {
                return Err(CommandError::ComponentConnected);
            }

            group.insert(contact.id);
        }
    }

    Ok(group.into_iter().collect())
}

type ViolationKey = (i32, i32, i32);

fn violations(board: &BasicBoard, ids: &[i32]) -> BTreeSet<ViolationKey> {
    ids.iter()
        .filter_map(|&id| board.item(id))
        .flat_map(|i| i.clearance_violations(board))
        .map(|v| {
            let (a, b) = (v.first_item.id, v.second_item.id);

            (a.min(b), a.max(b), v.layer)
        })
        .collect()
}

fn contacts(board: &BasicBoard, ids: &[i32]) -> BTreeMap<i32, Vec<i32>> {
    ids.iter()
        .filter_map(|&id| board.item(id))
        .map(|i| {
            (
                i.id,
                i.normal_contacts(board).values().map(|c| c.id).collect(),
            )
        })
        .collect()
}

fn move_component(
    board: &mut BasicBoard,
    component: i32,
    to: IntPoint,
    rotation: f64,
    flip: bool,
) -> Result<(), CommandError> {
    let Some(Point::Int(from)) = board.components.get(component).location() else {
        return Err(CommandError::UnknownComponent(component));
    };
    let group = move_group(board, component)?;
    let violations_before = violations(board, &group);
    let contacts_before = contacts(board, &group);
    let rotation = rotation.rem_euclid(360.0);

    let mut transforms = vec![Transform::Translate(to.difference_by(from))];

    if rotation != 0.0 {
        transforms.push(if rotation % 90.0 == 0.0 {
            Transform::Turn((rotation / 90.0) as i32, to)
        } else {
            Transform::Rotate(rotation, to)
        });
    }

    if flip {
        transforms.push(Transform::Mirror(to));
    }

    for transform in transforms {
        match transform {
            Transform::Translate(v) => board.components.move_by(component, &Vector::Int(v)),
            Transform::Turn(factor, pole) => {
                board.components.turn_90_degree(component, factor, pole)
            }
            Transform::Rotate(angle, pole) => board.components.rotate(component, angle, pole),
            Transform::Mirror(pole) => board.components.change_side(component, pole),
        }

        for &id in &group {
            transform_board_item(board, id, transform)?;
        }
    }

    let new_violations = violations(board, &group);

    if !new_violations.is_subset(&violations_before) || contacts(board, &group) != contacts_before {
        return Err(CommandError::MoveBlocked);
    }

    Ok(())
}

fn transform_board_item(
    board: &mut BasicBoard,
    id: i32,
    transform: Transform,
) -> Result<(), CommandError> {
    let layer_count = board.layer_count();
    let flip_style = board.components.flip_style_rotate_first();
    let mirrored_via = match (board.item(id).map(|i| &i.kind), transform) {
        (Some(ItemKind::Via(via)), Transform::Mirror(_)) => Some(
            board
                .library
                .mirrored_via_padstack(via.padstack_id)
                .ok_or(CommandError::MoveBlocked)?,
        ),
        _ => None,
    };
    let signal: Vec<bool> = board
        .layer_structure
        .layers
        .iter()
        .map(|l| l.is_signal)
        .collect();

    board.search_tree_manager_remove(id);
    board.item_list.save_for_undo(&Reverse(id));

    let mut result = Ok(());

    if let Some(item) = board.item_list.get_mut(&Reverse(id)) {
        let item = Arc::make_mut(item);
        result = transform_item(item, transform, layer_count, flip_style, &signal);

        if let (Some(padstack), ItemKind::Via(via)) = (mirrored_via, &mut item.kind) {
            via.padstack_id = padstack;
        }

        item.clear_derived_data();
    }

    board.item_list.note_content_change();
    board.search_tree_manager_insert(id);
    board.additional_update_after_change(id);
    board.notify_changed(id);

    result
}

fn transform_point(point: Point, transform: Transform) -> Point {
    match transform {
        Transform::Translate(v) => point.translate_by(&Vector::Int(v)),
        Transform::Turn(factor, pole) => point.turn_90_degree(factor, &Point::Int(pole)),
        Transform::Rotate(angle, pole) => Point::Int(
            point
                .to_float()
                .rotate(angle.to_radians(), pole.to_float())
                .round(),
        ),
        Transform::Mirror(pole) => point.mirror_vertical(&Point::Int(pole)),
    }
}

fn transform_translation(translation: &Vector, transform: Transform) -> Vector {
    match transform {
        Transform::Translate(v) => translation.add(&Vector::Int(v)),
        _ => transform_point(Point::ZERO.translate_by(translation), transform)
            .difference_by(&Point::ZERO),
    }
}

fn turned_degree(rotation: f64, transform: Transform, side_changed: bool, flip_style: bool) -> f64 {
    let delta = match transform {
        Transform::Turn(factor, _) => f64::from(factor * 90),
        Transform::Rotate(angle, _) if side_changed && flip_style => 360.0 - angle,
        Transform::Rotate(angle, _) => angle,
        _ => 0.0,
    };

    (rotation + delta).rem_euclid(360.0)
}

fn transform_item(
    item: &mut Item,
    transform: Transform,
    layer_count: i32,
    flip_style: bool,
    signal: &[bool],
) -> Result<(), CommandError> {
    let mirrored_layer = |layer: i32| layer_count - layer - 1;

    match &mut item.kind {
        ItemKind::Via(via) => {
            if let Point::Int(center) = transform_point(Point::Int(via.center), transform) {
                via.center = center;
            }
        }
        ItemKind::PolylineTrace(trace) => {
            trace.polyline = match transform {
                Transform::Translate(v) => trace.polyline.translate_by(&Vector::Int(v)),
                Transform::Turn(factor, pole) => Ok(trace.polyline.turn_90_degree(factor, pole)),
                Transform::Rotate(angle, pole) => {
                    trace.polyline.rotate_approx(angle, pole.to_float())
                }
                Transform::Mirror(pole) => Ok(trace.polyline.mirror_vertical(pole)),
            }
            .map_err(|_| CommandError::MoveBlocked)?;

            if let Transform::Mirror(_) = transform {
                trace.layer = mirrored_layer(trace.layer);

                if !signal[trace.layer as usize] {
                    return Err(CommandError::MoveBlocked);
                }
            }
        }
        ItemKind::ObstacleArea(area)
        | ItemKind::ViaObstacleArea(area)
        | ItemKind::WireObstacleArea(area)
        | ItemKind::ComponentObstacleArea(area) => {
            area.rotation_in_degree = turned_degree(
                area.rotation_in_degree,
                transform,
                area.side_changed,
                flip_style,
            );
            area.translation = transform_translation(&area.translation, transform);

            if let Transform::Mirror(_) = transform {
                area.side_changed = !area.side_changed;
                area.layer = mirrored_layer(area.layer);
            }
        }
        ItemKind::ComponentOutline(outline) => {
            outline.rotation_in_degree = turned_degree(
                outline.rotation_in_degree,
                transform,
                !outline.is_front,
                flip_style,
            );
            outline.translation = transform_translation(&outline.translation, transform);

            if let Transform::Mirror(_) = transform {
                outline.is_front = !outline.is_front;
            }
        }
        _ => {}
    }

    Ok(())
}
