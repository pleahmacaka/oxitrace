#[derive(Clone, Debug)]
pub struct Registry<T> {
    entries: Vec<T>,
    order: Vec<usize>,
}

impl<T> Default for Registry<T> {
    fn default() -> Self {
        Registry {
            entries: Vec::new(),
            order: Vec::new(),
        }
    }
}

impl<T> Registry<T> {
    pub fn push(&mut self, value: T) -> usize {
        self.entries.push(value);
        let id = self.entries.len() - 1;
        self.order.push(id);

        id
    }

    pub fn get(&self, id: usize) -> &T {
        &self.entries[id]
    }

    pub fn get_mut(&mut self, id: usize) -> &mut T {
        &mut self.entries[id]
    }

    pub fn count(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn id_at(&self, index: usize) -> usize {
        self.order[index]
    }

    pub fn ids(&self) -> &[usize] {
        &self.order
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.order.iter().map(|&id| (id, &self.entries[id]))
    }

    pub fn remove(&mut self, id: usize) -> bool {
        match self.order.iter().position(|&i| i == id) {
            Some(index) => {
                self.order.remove(index);

                true
            }
            None => false,
        }
    }

    pub fn position(&self, id: usize) -> Option<usize> {
        self.order.iter().position(|&i| i == id)
    }

    pub fn swap(&mut self, a: usize, b: usize) {
        self.order.swap(a, b);
    }
}
