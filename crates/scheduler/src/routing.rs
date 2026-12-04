use std::rc::Rc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_io::{AutorouteSettings, BoardReadResult, ParserInfo, read_board, write_ses};
use oxitrace_protocol::RouteOptions;
use oxitrace_router::pipeline::{JobControl, RoutingSummary, route_board_with};
use oxitrace_router::post_load::prepare_loaded_board;
use oxitrace_router::settings::RouterSettings;

pub struct LoadedBoard {
    pub board: Box<BasicBoard>,
    pub settings: RouterSettings,
    parser: ParserInfo,
    design_name: String,
}

impl LoadedBoard {
    pub fn load(
        bytes: &[u8],
        file_name: &str,
        options: &RouteOptions,
    ) -> Result<LoadedBoard, String> {
        let design_name = match file_name.rfind('.') {
            Some(dot) => &file_name[..dot],
            None => file_name,
        };

        let (mut board, parser, dsn) = match read_board(bytes, Some(file_name)) {
            BoardReadResult::Success {
                board,
                parser,
                autoroute_settings,
                ..
            } => (board, parser, autoroute_settings),
            BoardReadResult::OutlineMissing { .. } => {
                return Err(format!("{file_name}: board outline missing"));
            }
            BoardReadResult::ParseError { location, detail } => {
                return Err(format!("{file_name}: parse error at {location}: {detail}"));
            }
        };

        let mut settings = router_settings(options, &board, dsn.as_ref());
        prepare_loaded_board(&mut board, &mut settings);

        Ok(LoadedBoard {
            board,
            settings,
            parser,
            design_name: design_name.to_string(),
        })
    }

    pub fn route(&mut self, control: Option<Rc<dyn JobControl>>) -> RoutingSummary {
        route_board_with(&mut self.board, &self.settings, control)
    }

    pub fn design_name(&self) -> &str {
        &self.design_name
    }

    pub fn ses(&self) -> Result<Vec<u8>, String> {
        write_ses(&self.board, &self.parser, &self.design_name).map_err(|e| e.to_string())
    }
}

fn router_settings(
    options: &RouteOptions,
    board: &BasicBoard,
    dsn: Option<&AutorouteSettings>,
) -> RouterSettings {
    let mut settings = RouterSettings::default();
    settings.set_layer_count(board.layer_count().max(0) as usize);
    settings.optimizer_enabled = true;
    settings.fanout_enabled = true;

    if let Some(dsn) = dsn {
        apply_dsn_settings(&mut settings, dsn);
    }

    apply_route_options(&mut settings, options);

    settings
}

pub fn apply_route_options(settings: &mut RouterSettings, options: &RouteOptions) {
    if let Some(enabled) = options.optimizer_enabled {
        settings.optimizer_enabled = enabled;
    }

    if let Some(enabled) = options.fanout_enabled {
        settings.fanout_enabled = enabled;
    }

    if let Some(max_passes) = options.max_passes {
        settings.max_passes = max_passes;
    }

    if let Some(seconds) = options.job_timeout_seconds {
        settings.job_timeout_seconds = seconds;
    }

    if options.deterministic {
        settings.deterministic = true;
    }
}

fn apply_dsn_settings(settings: &mut RouterSettings, dsn: &AutorouteSettings) {
    settings.enabled = dsn.run_router;

    if let Some(vias_allowed) = dsn.vias_allowed {
        settings.vias_allowed = vias_allowed;
    }

    if let Some(costs) = dsn.via_costs {
        settings.set_via_costs(costs);
    }

    if let Some(costs) = dsn.plane_via_costs {
        settings.set_plane_via_costs(costs);
    }

    if let Some(costs) = dsn.start_ripup_costs {
        settings.set_start_ripup_costs(costs);
    }

    for (i, layer) in dsn.layers.iter().enumerate() {
        if let Some(active) = layer.active {
            settings.set_layer_active(i, active);
        }

        if let Some(horizontal) = layer.preferred_direction_is_horizontal {
            settings.set_preferred_direction_is_horizontal(i, horizontal);
        }

        if let Some(costs) = layer.preferred_direction_trace_costs {
            settings.set_preferred_direction_trace_costs(i, costs);
        }

        if let Some(costs) = layer.against_preferred_direction_trace_costs {
            settings.set_against_preferred_direction_trace_costs(i, costs);
        }
    }
}
