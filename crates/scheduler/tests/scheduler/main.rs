mod command;
mod manual;
mod routing;
mod scheduler;
mod session;

use std::path::PathBuf;

use oxitrace_protocol::RouteOptions;
use oxitrace_scheduler::LoadedBoard;

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/freerouting/fixtures")
        .join(name)
}

pub fn load(name: &str) -> LoadedBoard {
    let path = fixture(name);
    let bytes = std::fs::read(&path).expect("fixture exists");

    LoadedBoard::load(&bytes, name, &RouteOptions::default()).expect("fixture loads")
}
