// ported from: board/state/BoardObservers.java

use std::fmt;
use std::sync::Arc;
use std::sync::mpsc::Sender;

use crate::items::Item;

#[derive(Clone, Debug)]
pub enum BoardEvent {
    New(Item),
    Changed(Item),
    Deleted(i32),
    Attempt {
        item: i32,
        net: i32,
        state: String,
        max_id: i32,
    },
}

#[derive(Default)]
pub struct BoardObservers {
    sink: Option<Sender<BoardEvent>>,
}

impl BoardObservers {
    pub fn new(sink: Sender<BoardEvent>) -> BoardObservers {
        BoardObservers { sink: Some(sink) }
    }

    pub fn notify(&self, event: impl FnOnce() -> BoardEvent) {
        if let Some(sink) = &self.sink {
            let _ = sink.send(event());
        }
    }

    pub fn notify_new(&self, item: &Arc<Item>) {
        self.notify(|| BoardEvent::New(Item::clone(item)));
    }

    pub fn notify_changed(&self, item: &Arc<Item>) {
        self.notify(|| BoardEvent::Changed(Item::clone(item)));
    }

    pub fn notify_deleted(&self, id: i32) {
        self.notify(|| BoardEvent::Deleted(id));
    }
}

// transient as in Java: copied boards (history, restore, fallback inputs) stop notifying
impl Clone for BoardObservers {
    fn clone(&self) -> BoardObservers {
        BoardObservers::default()
    }
}

impl fmt::Debug for BoardObservers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoardObservers")
            .field("active", &self.sink.is_some())
            .finish()
    }
}
