pub use oxitrace_board as board;
pub use oxitrace_geometry as geometry;
pub use oxitrace_io as io;
pub use oxitrace_protocol as protocol;
pub use oxitrace_router as router;
pub use oxitrace_scheduler as scheduler;

pub use oxitrace_protocol::RouteOptions;
pub use oxitrace_router::pipeline::RoutingSummary;
pub use oxitrace_scheduler::LoadedBoard;

pub fn route(
    bytes: &[u8],
    file_name: &str,
    options: &RouteOptions,
) -> Result<(Vec<u8>, RoutingSummary), String> {
    let mut board = LoadedBoard::load(bytes, file_name, options)?;
    let summary = board.route(None);

    Ok((board.result()?, summary))
}
