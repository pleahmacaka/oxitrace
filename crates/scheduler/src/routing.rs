use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_io::{
    AutorouteSettings, BoardReadResult, ParserInfo, kicad, read_board, read_rules,
    read_rules_router_settings, write_ses,
};
use oxitrace_protocol::RouteOptions;
use oxitrace_router::pipeline::{JobControl, RoutingSummary, route_board_with};
use oxitrace_router::post_load::{prepare_loaded_board, prepare_loaded_kicad_board};
use oxitrace_router::settings::RouterSettings;

pub struct LoadedBoard {
    pub board: Box<BasicBoard>,
    pub settings: RouterSettings,
    parser: ParserInfo,
    design_name: String,
    kicad_input: bool,
}

impl LoadedBoard {
    pub fn load(
        bytes: &[u8],
        file_name: &str,
        options: &RouteOptions,
    ) -> Result<LoadedBoard, String> {
        LoadedBoard::load_with_rules(bytes, file_name, None, options)
    }

    pub fn load_with_rules(
        bytes: &[u8],
        file_name: &str,
        rules: Option<&[u8]>,
        options: &RouteOptions,
    ) -> Result<LoadedBoard, String> {
        let design_name = match file_name.rfind('.') {
            Some(dot) => &file_name[..dot],
            None => file_name,
        };

        let kicad_input = kicad::is_json_payload(bytes) || has_json_extension(file_name);
        let read_result = if kicad_input {
            kicad::read_board(bytes, Some(design_name))
        } else {
            read_board(bytes, Some(file_name))
        };

        let (mut board, parser, dsn) = match read_result {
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

        let rules = rules.filter(|_| !kicad_input);

        if let Some(rules) = rules {
            read_rules(rules, &mut board, &parser).map_err(|e| format!("{file_name}: {e}"))?;
        }

        let rules_settings = rules.and_then(read_rules_router_settings);
        let mut settings = router_settings(options, &board, dsn.as_ref(), rules_settings.as_ref());

        if kicad_input {
            prepare_loaded_kicad_board(&mut board, &mut settings);
        } else {
            prepare_loaded_board(&mut board, &mut settings);
        }

        Ok(LoadedBoard {
            board,
            settings,
            parser,
            design_name: design_name.to_string(),
            kicad_input,
        })
    }

    pub fn route(&mut self, control: Option<Arc<dyn JobControl>>) -> RoutingSummary {
        route_board_with(&mut self.board, &self.settings, control)
    }

    pub fn design_name(&self) -> &str {
        &self.design_name
    }

    pub fn ses(&self) -> Result<Vec<u8>, String> {
        write_ses(&self.board, &self.parser, &self.design_name).map_err(|e| e.to_string())
    }

    pub fn kicad_input(&self) -> bool {
        self.kicad_input
    }

    pub fn kicad_session(&self) -> Vec<u8> {
        kicad::write_json(&self.board, Some(&self.design_name)).into_bytes()
    }

    pub fn result(&self) -> Result<Vec<u8>, String> {
        if self.kicad_input {
            Ok(self.kicad_session())
        } else {
            self.ses()
        }
    }

    pub fn session_writer(&self, json: bool) -> SessionWriter {
        SessionWriter {
            parser: self.parser.clone(),
            design_name: self.design_name.clone(),
            json,
        }
    }

    pub fn result_file_name(&self) -> String {
        let extension = if self.kicad_input { "json" } else { "ses" };

        format!("{}.{extension}", self.design_name)
    }
}

pub fn has_json_extension(file_name: &str) -> bool {
    std::path::Path::new(file_name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
}

fn router_settings(
    options: &RouteOptions,
    board: &BasicBoard,
    dsn: Option<&AutorouteSettings>,
    rules: Option<&AutorouteSettings>,
) -> RouterSettings {
    let mut settings = RouterSettings::default();
    settings.set_layer_count(board.layer_count().max(0) as usize);
    settings.optimizer_enabled = true;
    settings.fanout_enabled = true;

    if let Some(dsn) = dsn {
        apply_dsn_settings(&mut settings, dsn);
    }

    if let Some(rules) = rules {
        apply_dsn_settings(&mut settings, rules);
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

    if let Some(threads) = options.optimizer_threads {
        settings.optimizer.max_threads = threads;
    }

    if let Some(threads) = options.autoroute_threads {
        settings.autoroute_max_threads = threads;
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

pub struct SessionWriter {
    parser: ParserInfo,
    design_name: String,
    json: bool,
}

impl SessionWriter {
    pub fn write(&self, board: &BasicBoard) -> Result<Vec<u8>, String> {
        if self.json {
            Ok(kicad::write_json(board, Some(&self.design_name)).into_bytes())
        } else {
            write_ses(board, &self.parser, &self.design_name).map_err(|e| e.to_string())
        }
    }
}
