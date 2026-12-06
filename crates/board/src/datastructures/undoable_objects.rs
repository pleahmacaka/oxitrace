// ported from: datastructures/UndoableObjects.java

use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

pub trait Storable: Clone {
    type Key: Ord + Clone + std::fmt::Debug;

    fn key(&self) -> Self::Key;

    fn lookup_index(_key: &Self::Key) -> Option<i32> {
        None
    }
}

pub type NodeId = usize;

#[derive(Clone, Debug)]
struct ObjectMap<T: Storable> {
    ordered: BTreeMap<T::Key, NodeId>,
    indexed: FxHashMap<i32, NodeId>,
}

impl<T: Storable> Default for ObjectMap<T> {
    fn default() -> Self {
        ObjectMap {
            ordered: BTreeMap::new(),
            indexed: FxHashMap::default(),
        }
    }
}

impl<T: Storable> ObjectMap<T> {
    fn get(&self, key: &T::Key) -> Option<&NodeId> {
        match T::lookup_index(key) {
            Some(index) => self.indexed.get(&index),
            None => self.ordered.get(key),
        }
    }

    fn contains_key(&self, key: &T::Key) -> bool {
        self.get(key).is_some()
    }

    fn insert(&mut self, key: T::Key, id: NodeId) {
        if let Some(index) = T::lookup_index(&key) {
            self.indexed.insert(index, id);
        }

        self.ordered.insert(key, id);
    }

    fn remove(&mut self, key: &T::Key) {
        if let Some(index) = T::lookup_index(key) {
            self.indexed.remove(&index);
        }

        self.ordered.remove(key);
    }

    fn iter(&self) -> impl Iterator<Item = (&T::Key, &NodeId)> {
        self.ordered.iter()
    }

    fn values(&self) -> impl Iterator<Item = &NodeId> {
        self.ordered.values()
    }

    fn len(&self) -> usize {
        self.ordered.len()
    }

    fn is_empty(&self) -> bool {
        self.ordered.is_empty()
    }
}

#[derive(Clone, Debug)]
struct Node<T> {
    object: T,
    level: usize,
    undo: Option<NodeId>,
    redo: Option<NodeId>,
}

#[derive(Clone, Debug)]
pub struct UndoableObjects<T: Storable> {
    nodes: Vec<Option<Node<T>>>,
    free: Vec<NodeId>,
    objects: ObjectMap<T>,
    deleted_objects_stack: Vec<Vec<NodeId>>,
    stack_level: usize,
    redo_possible: bool,
    version: u64,
    content_version: u64,
    live_after_collect: usize,
}

impl<T: Storable> Default for UndoableObjects<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Storable> UndoableObjects<T> {
    pub fn new() -> UndoableObjects<T> {
        UndoableObjects {
            nodes: Vec::new(),
            free: Vec::new(),
            objects: ObjectMap::default(),
            deleted_objects_stack: Vec::new(),
            stack_level: 0,
            redo_possible: false,
            version: 0,
            content_version: 0,
            live_after_collect: 0,
        }
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn content_version(&self) -> u64 {
        self.content_version
    }

    pub fn note_content_change(&mut self) {
        self.content_version += 1;
    }

    pub fn stack_level(&self) -> usize {
        self.stack_level
    }

    fn node(&self, id: NodeId) -> &Node<T> {
        self.nodes[id].as_ref().expect("live undo node")
    }

    fn node_mut(&mut self, id: NodeId) -> &mut Node<T> {
        self.nodes[id].as_mut().expect("live undo node")
    }

    fn alloc(&mut self, object: T, level: usize) -> NodeId {
        let node = Node {
            object,
            level,
            undo: None,
            redo: None,
        };

        match self.free.pop() {
            Some(id) => {
                self.nodes[id] = Some(node);

                id
            }
            None => {
                self.nodes.push(Some(node));

                self.nodes.len() - 1
            }
        }
    }

    pub fn object(&self, node: NodeId) -> &T {
        &self.node(node).object
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.objects.values().filter_map(|&id| {
            let node = self.node(id);

            (node.level <= self.stack_level).then_some(&node.object)
        })
    }

    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub fn get(&self, key: &T::Key) -> Option<&T> {
        self.objects.get(key).map(|&id| &self.node(id).object)
    }

    pub fn get_mut(&mut self, key: &T::Key) -> Option<&mut T> {
        let id = *self.objects.get(key)?;

        Some(&mut self.node_mut(id).object)
    }

    pub fn contains(&self, key: &T::Key) -> bool {
        self.objects.contains_key(key)
    }

    pub fn insert(&mut self, object: T) {
        self.disable_redo();
        self.version += 1;
        self.content_version += 1;

        let key = object.key();
        let id = self.alloc(object, self.stack_level);
        self.objects.insert(key, id);
    }

    pub fn delete(&mut self, key: &T::Key) -> bool {
        self.disable_redo();

        let Some(&id) = self.objects.get(key) else {
            return false;
        };

        if !self.deleted_objects_stack.is_empty() {
            let node = self.node(id);
            let entry = if node.level < self.stack_level {
                Some(id)
            } else {
                node.undo
            };

            if let Some(entry) = entry {
                self.deleted_objects_stack
                    .last_mut()
                    .expect("non-empty stack")
                    .push(entry);
            }
        }

        self.objects.remove(key);
        self.version += 1;
        self.content_version += 1;

        true
    }

    pub fn generate_snapshot(&mut self) {
        self.disable_redo();
        self.deleted_objects_stack.push(Vec::new());
        self.stack_level += 1;
        self.version += 1;
    }

    pub fn undo(
        &mut self,
        mut cancelled: Option<&mut Vec<NodeId>>,
        mut restored: Option<&mut Vec<NodeId>>,
    ) -> bool {
        if self.stack_level == 0 {
            return false;
        }

        let current: Vec<NodeId> = self.objects.values().copied().collect();

        for id in current {
            if self.node(id).level != self.stack_level {
                continue;
            }

            if let Some(undo) = self.node(id).undo {
                self.node_mut(undo).redo = Some(id);
                let key = self.node(id).object.key();
                self.objects.insert(key, undo);

                if let Some(r) = restored.as_deref_mut() {
                    r.push(undo);
                }
            }

            if let Some(c) = cancelled.as_deref_mut() {
                c.push(id);
            }
        }

        let delete_list = self.deleted_objects_stack[self.stack_level - 1].clone();

        for deleted in delete_list {
            let key = self.node(deleted).object.key();
            self.objects.insert(key, deleted);

            if let Some(r) = restored.as_deref_mut() {
                r.push(deleted);
            }
        }

        self.stack_level -= 1;
        self.version += 1;
        self.content_version += 1;
        self.redo_possible = true;

        true
    }

    pub fn redo(
        &mut self,
        mut cancelled: Option<&mut Vec<NodeId>>,
        mut restored: Option<&mut Vec<NodeId>>,
    ) -> bool {
        if self.stack_level >= self.deleted_objects_stack.len() {
            return false;
        }

        self.stack_level += 1;
        self.version += 1;
        self.content_version += 1;

        let current: Vec<NodeId> = self.objects.values().copied().collect();

        for id in current {
            let node = self.node(id);

            match node.redo {
                Some(redo) if self.node(redo).level == self.stack_level => {
                    let key = node.object.key();
                    self.objects.insert(key, redo);

                    if let Some(c) = cancelled.as_deref_mut() {
                        c.push(id);
                    }

                    if let Some(r) = restored.as_deref_mut() {
                        r.push(redo);
                    }
                }
                _ => {
                    if node.level == self.stack_level
                        && let Some(r) = restored.as_deref_mut()
                    {
                        r.push(id);
                    }
                }
            }
        }

        let delete_list = self.deleted_objects_stack[self.stack_level - 1].clone();

        for mut deleted in delete_list {
            while let Some(redo) = self.node(deleted).redo
                && self.node(redo).level <= self.stack_level
            {
                deleted = redo;
            }

            let key = self.node(deleted).object.key();
            self.objects.remove(&key);

            let was_restored = match restored.as_deref_mut() {
                Some(r) => match r.iter().position(|&n| n == deleted) {
                    Some(index) => {
                        r.remove(index);

                        true
                    }
                    None => false,
                },
                None => false,
            };

            if !was_restored && let Some(c) = cancelled.as_deref_mut() {
                c.push(deleted);
            }
        }

        true
    }

    pub fn changes_since_snapshot(
        &self,
        before: &mut Vec<NodeId>,
        after: &mut Vec<NodeId>,
    ) -> bool {
        if self.stack_level == 0 {
            return false;
        }

        for &id in self.objects.values() {
            let node = self.node(id);

            if node.level != self.stack_level {
                continue;
            }

            after.push(id);

            if let Some(undo) = node.undo
                && self.node(undo).level < self.stack_level
            {
                before.push(undo);
            }
        }

        before.extend_from_slice(&self.deleted_objects_stack[self.stack_level - 1]);

        true
    }

    pub fn pop_snapshot(&mut self) -> bool {
        self.disable_redo();

        if self.stack_level == 0 {
            return false;
        }

        let current: Vec<NodeId> = self.objects.values().copied().collect();

        for id in current {
            let node = self.node(id);

            if node.level == self.stack_level - 1 {
                if let Some(redo) = node.redo
                    && self.node(redo).level == self.stack_level
                {
                    let undo = node.undo;
                    self.node_mut(redo).undo = undo;

                    if let Some(undo) = undo {
                        self.node_mut(undo).redo = Some(redo);
                    }
                }
            } else if node.level >= self.stack_level {
                self.node_mut(id).level -= 1;
            }
        }

        let size = self.deleted_objects_stack.len();

        if size >= 2 {
            let from = std::mem::take(&mut self.deleted_objects_stack[size - 1]);
            let mut moved = Vec::new();

            for deleted in from {
                let node = self.node(deleted);

                if node.level < self.stack_level - 1 {
                    moved.push(deleted);
                } else if let Some(undo) = node.undo {
                    moved.push(undo);
                }
            }

            self.deleted_objects_stack[size - 2].extend(moved);
        }

        self.deleted_objects_stack.pop();
        self.stack_level -= 1;
        self.version += 1;
        self.collect_if_needed();

        true
    }

    pub fn save_for_undo(&mut self, key: &T::Key) {
        self.content_version += 1;
        self.disable_redo();

        let Some(&id) = self.objects.get(key) else {
            return;
        };

        let node = self.node(id);

        if node.level < self.stack_level {
            let clone = node.object.clone();
            let level = node.level;
            let undo = node.undo;
            let old = self.alloc(clone, level);
            self.node_mut(old).undo = undo;
            self.node_mut(old).redo = Some(id);

            let stack_level = self.stack_level;
            let current = self.node_mut(id);
            current.undo = Some(old);
            current.level = stack_level;
        }
    }

    fn disable_redo(&mut self) {
        if !self.redo_possible {
            return;
        }

        self.redo_possible = false;
        self.deleted_objects_stack.truncate(self.stack_level);

        let stack_level = self.stack_level;
        let mut removed = Vec::new();

        for (key, &id) in self.objects.iter() {
            if self.node(id).level > stack_level {
                removed.push(key.clone());
            }
        }

        for key in removed {
            self.objects.remove(&key);
        }

        let current: Vec<NodeId> = self.objects.values().copied().collect();

        for id in current {
            if self.node(id).level == stack_level {
                self.node_mut(id).redo = None;
            }
        }

        self.collect_if_needed();
    }

    fn collect_if_needed(&mut self) {
        let live = self.nodes.len() - self.free.len();

        if live > 2 * self.live_after_collect + 1024 {
            self.collect_garbage();
        }
    }

    fn collect_garbage(&mut self) {
        let mut reachable = vec![false; self.nodes.len()];
        let mut stack: Vec<NodeId> = self.objects.values().copied().collect();
        stack.extend(self.deleted_objects_stack.iter().flatten().copied());

        while let Some(id) = stack.pop() {
            if reachable[id] {
                continue;
            }

            reachable[id] = true;
            let node = self.node(id);
            stack.extend(node.undo);
            stack.extend(node.redo);
        }

        for (id, keep) in reachable.into_iter().enumerate() {
            if !keep && self.nodes[id].is_some() {
                self.nodes[id] = None;
                self.free.push(id);
            }
        }

        self.live_after_collect = self.nodes.len() - self.free.len();
    }
}
