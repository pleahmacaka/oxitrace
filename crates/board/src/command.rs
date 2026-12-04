use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use oxitrace_geometry::{IntPoint, Point, Polyline, Vector};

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
    DeleteItems {
        ids: Vec<i32>,
    },
    MoveComponent {
        component: i32,
        to: IntPoint,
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
    NothingToUndo,
    NothingToRedo,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::UnknownNet(net) => write!(f, "unknown net {net}"),
            CommandError::UnknownLayer(layer) => write!(f, "unknown layer {layer}"),
            CommandError::UnknownComponent(id) => write!(f, "unknown component {id}"),
            CommandError::InvalidTrace => write!(f, "a trace needs two distinct points"),
            CommandError::NothingToUndo => write!(f, "nothing to undo"),
            CommandError::NothingToRedo => write!(f, "nothing to redo"),
        }
    }
}

impl std::error::Error for CommandError {}

#[derive(Clone, Default)]
pub struct ItemSnapshot {
    items: BTreeMap<i32, Rc<Item>>,
}

impl ItemSnapshot {
    pub fn of(board: &BasicBoard) -> ItemSnapshot {
        ItemSnapshot {
            items: board.items().map(|i| (i.id, Rc::clone(i))).collect(),
        }
    }

    pub fn items(&self) -> impl Iterator<Item = &Rc<Item>> {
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
    pub added: Vec<Rc<Item>>,
    pub removed: Vec<i32>,
    pub changed: Vec<Rc<Item>>,
}

impl BoardDiff {
    pub fn between(before: &ItemSnapshot, after: &ItemSnapshot) -> BoardDiff {
        let mut diff = BoardDiff::default();

        for (id, item) in &after.items {
            match before.items.get(id) {
                None => diff.added.push(Rc::clone(item)),
                Some(old) if !Rc::ptr_eq(old, item) => {
                    diff.changed.push(Rc::clone(item));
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

impl Command {
    pub fn apply(&self, board: &mut BasicBoard) -> Result<BoardDiff, CommandError> {
        let before = ItemSnapshot::of(board);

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
                edit.edit(board);
            }
        }

        Ok(BoardDiff::between(&before, &ItemSnapshot::of(board)))
    }

    fn validate(&self, board: &BasicBoard) -> Result<(), CommandError> {
        match self {
            Command::AddTrace {
                net, points, layer, ..
            } => {
                if board.rules.nets.get(*net).is_none() {
                    return Err(CommandError::UnknownNet(*net));
                }

                if *layer < 0 || *layer >= board.layer_count() {
                    return Err(CommandError::UnknownLayer(*layer));
                }

                let distinct = points.windows(2).any(|w| w[0] != w[1]);

                if !distinct {
                    return Err(CommandError::InvalidTrace);
                }
            }
            Command::MoveComponent { component, .. } => {
                let known = *component >= 1 && (*component as usize) <= board.components.count();

                if !known || board.components.get(*component).location().is_none() {
                    return Err(CommandError::UnknownComponent(*component));
                }
            }
            Command::DeleteItems { .. } | Command::Undo | Command::Redo => {}
        }

        Ok(())
    }

    fn edit(&self, board: &mut BasicBoard) {
        match self {
            Command::AddTrace {
                net,
                points,
                layer,
                width,
            } => {
                let corners: Vec<Point> = points.iter().map(|p| Point::Int(*p)).collect();
                let Ok(polyline) = Polyline::from_corners(&corners) else {
                    return;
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
            Command::MoveComponent { component, to } => move_component(board, *component, *to),
            Command::Undo | Command::Redo => {}
        }
    }
}

fn move_component(board: &mut BasicBoard, component: i32, to: IntPoint) {
    let Some(Point::Int(from)) = board.components.get(component).location() else {
        return;
    };
    let vector = Vector::new(to.x - from.x, to.y - from.y);
    board.components.move_by(component, &vector);

    let ids: Vec<i32> = board
        .items()
        .filter(|i| i.component_id == component)
        .map(|i| i.id)
        .collect();

    for &id in &ids {
        board.search_tree_manager_remove(id);
        board.item_list.save_for_undo(&Reverse(id));

        if let Some(item) = board.item_list.get_mut(&Reverse(id)) {
            translate_item(Rc::make_mut(item), &vector);
        }

        board.item_list.note_content_change();
        board.search_tree_manager_insert(id);
        board.additional_update_after_change(id);
        board.notify_changed(id);
    }
}

fn translate_item(item: &mut Item, vector: &Vector) {
    match &mut item.kind {
        ItemKind::Via(via) => {
            if let Point::Int(center) = Point::Int(via.center).translate_by(vector) {
                via.center = center;
            }
        }
        ItemKind::ObstacleArea(area)
        | ItemKind::ViaObstacleArea(area)
        | ItemKind::WireObstacleArea(area)
        | ItemKind::ComponentObstacleArea(area) => {
            area.translation = area.translation.add(vector);
        }
        ItemKind::ComponentOutline(outline) => {
            outline.translation = outline.translation.add(vector);
        }
        _ => {}
    }

    item.clear_derived_data();
}
