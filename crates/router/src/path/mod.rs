pub mod connection;
pub mod found_connection_inserter;
pub mod found_connection_locator;
mod found_connection_locator_45_degree;
mod found_connection_locator_any_angle;
pub mod planned_connection;

pub use connection::Connection;
pub use found_connection_inserter::FoundConnectionInserter;
pub use found_connection_locator::{FoundConnectionLocator, ResultItem};
pub use planned_connection::{PlannedConnection, Segment};
