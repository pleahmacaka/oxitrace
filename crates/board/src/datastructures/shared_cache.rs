use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Debug, Default)]
pub struct SharedCache<T>(Mutex<T>);

impl<T> SharedCache<T> {
    pub fn new(value: T) -> SharedCache<T> {
        SharedCache(Mutex::new(value))
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: Clone> Clone for SharedCache<T> {
    fn clone(&self) -> Self {
        SharedCache::new(self.lock().clone())
    }
}
