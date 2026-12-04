// ported from: datastructures/Stoppable.java

pub trait Stoppable {
    fn request_stop(&self);

    fn is_stop_requested(&self) -> bool;
}
