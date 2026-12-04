#[derive(Clone, Debug)]
struct Node<T> {
    value: T,
    left: Option<usize>,
    right: Option<usize>,
    parent: Option<usize>,
    red: bool,
}

#[derive(Clone, Debug)]
pub struct JavaTreeSet<T> {
    nodes: Vec<Node<T>>,
    root: Option<usize>,
}

impl<T> Default for JavaTreeSet<T> {
    fn default() -> Self {
        JavaTreeSet {
            nodes: Vec::new(),
            root: None,
        }
    }
}

impl<T> JavaTreeSet<T> {
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn insert(&mut self, value: T, compare: impl Fn(&T, &T) -> i32) -> bool {
        let Some(mut current) = self.root else {
            self.nodes.push(Node {
                value,
                left: None,
                right: None,
                parent: None,
                red: false,
            });
            self.root = Some(0);

            return true;
        };

        let (parent, goes_left) = loop {
            let cmp = compare(&value, &self.nodes[current].value);
            let next = if cmp < 0 {
                self.nodes[current].left
            } else if cmp > 0 {
                self.nodes[current].right
            } else {
                return false;
            };

            match next {
                Some(n) => current = n,
                None => break (current, cmp < 0),
            }
        };

        let id = self.nodes.len();
        self.nodes.push(Node {
            value,
            left: None,
            right: None,
            parent: Some(parent),
            red: true,
        });

        if goes_left {
            self.nodes[parent].left = Some(id);
        } else {
            self.nodes[parent].right = Some(id);
        }

        self.fix_after_insertion(id);

        true
    }

    pub fn pop_first(&mut self) -> Option<T> {
        let mut first = self.root?;

        while let Some(left) = self.nodes[first].left {
            first = left;
        }

        self.delete_entry(first);

        Some(self.detach(first))
    }

    fn delete_entry(&mut self, p: usize) {
        let replacement = self.nodes[p].left.or(self.nodes[p].right);
        let parent = self.nodes[p].parent;

        if let Some(r) = replacement {
            self.nodes[r].parent = parent;
            self.replace_child(parent, p, Some(r));
            self.nodes[p].left = None;
            self.nodes[p].right = None;
            self.nodes[p].parent = None;

            if !self.nodes[p].red {
                self.fix_after_deletion(Some(r));
            }
        } else if parent.is_none() {
            self.root = None;
        } else {
            if !self.nodes[p].red {
                self.fix_after_deletion(Some(p));
            }

            if let Some(pp) = self.nodes[p].parent {
                if self.nodes[pp].left == Some(p) {
                    self.nodes[pp].left = None;
                } else if self.nodes[pp].right == Some(p) {
                    self.nodes[pp].right = None;
                }

                self.nodes[p].parent = None;
            }
        }
    }

    fn replace_child(&mut self, parent: Option<usize>, old: usize, new: Option<usize>) {
        match parent {
            None => self.root = new,
            Some(pp) if self.nodes[pp].left == Some(old) => self.nodes[pp].left = new,
            Some(pp) => self.nodes[pp].right = new,
        }
    }

    fn detach(&mut self, p: usize) -> T {
        let last = self.nodes.len() - 1;

        if p != last {
            let parent = self.nodes[last].parent;

            if parent.is_some() || self.root == Some(last) {
                self.replace_child(parent, last, Some(p));
            }

            for child in [self.nodes[last].left, self.nodes[last].right]
                .into_iter()
                .flatten()
            {
                self.nodes[child].parent = Some(p);
            }
        }

        self.nodes.swap_remove(p).value
    }

    fn fix_after_deletion(&mut self, start: Option<usize>) {
        let mut x = start;

        while x != self.root && !self.is_red(x) {
            if x == self.left_of(self.parent_of(x)) {
                let mut sib = self.right_of(self.parent_of(x));

                if self.is_red(sib) {
                    self.set_red(sib, false);
                    self.set_red(self.parent_of(x), true);
                    self.rotate_left(self.parent_of(x));
                    sib = self.right_of(self.parent_of(x));
                }

                if !self.is_red(self.left_of(sib)) && !self.is_red(self.right_of(sib)) {
                    self.set_red(sib, true);
                    x = self.parent_of(x);
                } else {
                    if !self.is_red(self.right_of(sib)) {
                        self.set_red(self.left_of(sib), false);
                        self.set_red(sib, true);
                        self.rotate_right(sib);
                        sib = self.right_of(self.parent_of(x));
                    }

                    let parent_red = self.is_red(self.parent_of(x));
                    self.set_red(sib, parent_red);
                    self.set_red(self.parent_of(x), false);
                    self.set_red(self.right_of(sib), false);
                    self.rotate_left(self.parent_of(x));
                    x = self.root;
                }
            } else {
                let mut sib = self.left_of(self.parent_of(x));

                if self.is_red(sib) {
                    self.set_red(sib, false);
                    self.set_red(self.parent_of(x), true);
                    self.rotate_right(self.parent_of(x));
                    sib = self.left_of(self.parent_of(x));
                }

                if !self.is_red(self.right_of(sib)) && !self.is_red(self.left_of(sib)) {
                    self.set_red(sib, true);
                    x = self.parent_of(x);
                } else {
                    if !self.is_red(self.left_of(sib)) {
                        self.set_red(self.right_of(sib), false);
                        self.set_red(sib, true);
                        self.rotate_left(sib);
                        sib = self.left_of(self.parent_of(x));
                    }

                    let parent_red = self.is_red(self.parent_of(x));
                    self.set_red(sib, parent_red);
                    self.set_red(self.parent_of(x), false);
                    self.set_red(self.left_of(sib), false);
                    self.rotate_right(self.parent_of(x));
                    x = self.root;
                }
            }
        }

        self.set_red(x, false);
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn to_vec(&self) -> Vec<&T> {
        self.order()
            .into_iter()
            .map(|i| &self.nodes[i].value)
            .collect()
    }

    pub fn into_vec(self) -> Vec<T> {
        let order = self.order();
        let mut values: Vec<Option<T>> = self.nodes.into_iter().map(|n| Some(n.value)).collect();

        order.into_iter().filter_map(|i| values[i].take()).collect()
    }

    fn order(&self) -> Vec<usize> {
        let mut result = Vec::with_capacity(self.nodes.len());
        let mut stack = Vec::new();
        let mut current = self.root;

        while current.is_some() || !stack.is_empty() {
            while let Some(c) = current {
                stack.push(c);
                current = self.nodes[c].left;
            }

            let Some(c) = stack.pop() else {
                break;
            };
            result.push(c);
            current = self.nodes[c].right;
        }

        result
    }

    fn parent_of(&self, n: Option<usize>) -> Option<usize> {
        n.and_then(|n| self.nodes[n].parent)
    }

    fn left_of(&self, n: Option<usize>) -> Option<usize> {
        n.and_then(|n| self.nodes[n].left)
    }

    fn right_of(&self, n: Option<usize>) -> Option<usize> {
        n.and_then(|n| self.nodes[n].right)
    }

    fn is_red(&self, n: Option<usize>) -> bool {
        n.is_some_and(|n| self.nodes[n].red)
    }

    fn set_red(&mut self, n: Option<usize>, red: bool) {
        if let Some(n) = n {
            self.nodes[n].red = red;
        }
    }

    fn fix_after_insertion(&mut self, inserted: usize) {
        let mut x = Some(inserted);

        while x.is_some() && x != self.root && self.is_red(self.parent_of(x)) {
            let parent = self.parent_of(x);
            let grandparent = self.parent_of(parent);

            if parent == self.left_of(grandparent) {
                let uncle = self.right_of(grandparent);

                if self.is_red(uncle) {
                    self.set_red(parent, false);
                    self.set_red(uncle, false);
                    self.set_red(grandparent, true);
                    x = grandparent;
                } else {
                    if x == self.right_of(parent) {
                        x = parent;
                        self.rotate_left(x);
                    }

                    let parent = self.parent_of(x);
                    let grandparent = self.parent_of(parent);
                    self.set_red(parent, false);
                    self.set_red(grandparent, true);
                    self.rotate_right(grandparent);
                }
            } else {
                let uncle = self.left_of(grandparent);

                if self.is_red(uncle) {
                    self.set_red(parent, false);
                    self.set_red(uncle, false);
                    self.set_red(grandparent, true);
                    x = grandparent;
                } else {
                    if x == self.left_of(parent) {
                        x = parent;
                        self.rotate_right(x);
                    }

                    let parent = self.parent_of(x);
                    let grandparent = self.parent_of(parent);
                    self.set_red(parent, false);
                    self.set_red(grandparent, true);
                    self.rotate_left(grandparent);
                }
            }
        }

        let root = self.root;
        self.set_red(root, false);
    }

    fn rotate_left(&mut self, p: Option<usize>) {
        let Some(p) = p else {
            return;
        };
        let Some(r) = self.nodes[p].right else {
            return;
        };

        self.nodes[p].right = self.nodes[r].left;

        if let Some(rl) = self.nodes[r].left {
            self.nodes[rl].parent = Some(p);
        }

        self.nodes[r].parent = self.nodes[p].parent;

        match self.nodes[p].parent {
            None => self.root = Some(r),
            Some(pp) if self.nodes[pp].left == Some(p) => self.nodes[pp].left = Some(r),
            Some(pp) => self.nodes[pp].right = Some(r),
        }

        self.nodes[r].left = Some(p);
        self.nodes[p].parent = Some(r);
    }

    fn rotate_right(&mut self, p: Option<usize>) {
        let Some(p) = p else {
            return;
        };
        let Some(l) = self.nodes[p].left else {
            return;
        };

        self.nodes[p].left = self.nodes[l].right;

        if let Some(lr) = self.nodes[l].right {
            self.nodes[lr].parent = Some(p);
        }

        self.nodes[l].parent = self.nodes[p].parent;

        match self.nodes[p].parent {
            None => self.root = Some(l),
            Some(pp) if self.nodes[pp].right == Some(p) => self.nodes[pp].right = Some(l),
            Some(pp) => self.nodes[pp].left = Some(l),
        }

        self.nodes[l].right = Some(p);
        self.nodes[p].parent = Some(l);
    }
}
