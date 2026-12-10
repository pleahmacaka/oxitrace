use std::sync::Arc;

use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_io::{
    AutorouteSettings, BoardReadResult, ParserInfo, kicad, read_board, read_rules,
    read_rules_router_settings, replace_routes_with_session, write_ses,
};
use oxitrace_protocol::RouteOptions;
use oxitrace_router::diffpair::{DiffPair, route_with_pairs};
use oxitrace_router::pipeline::{JobControl, RoutingSummary, route_board_with};
use oxitrace_router::post_load::{prepare_loaded_board, prepare_loaded_kicad_board};
use oxitrace_router::settings::RouterSettings;

pub struct LoadedBoard {
    pub board: Box<BasicBoard>,
    pub settings: RouterSettings,
    parser: ParserInfo,
    design_name: String,
    kicad_input: bool,
    kicad_pcb: Option<Arc<KiCadPcb>>,
}

struct KiCadPcb {
    text: String,
    json: kicad::KiCadBoardJson,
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

        let kicad_pcb = kicad_pcb(bytes, design_name)?;
        let converted = kicad_pcb
            .as_ref()
            .map(|pcb| serde_json::to_vec(&pcb.json).map_err(|e| e.to_string()))
            .transpose()?;
        let bytes = converted.as_deref().unwrap_or(bytes);
        let kicad_input =
            kicad_pcb.is_some() || kicad::is_json_payload(bytes) || has_json_extension(file_name);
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
        apply_settings(&mut settings, &mut board, &options.settings)
            .map_err(|e| format!("{file_name}: {e}"))?;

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
            kicad_pcb: kicad_pcb.map(Arc::new),
        })
    }

    pub fn route(&mut self, control: Option<Arc<dyn JobControl>>) -> RoutingSummary {
        route_board_with(&mut self.board, &self.settings, control)
    }

    pub fn import_session(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.kicad_input {
            kicad::import_session(bytes, &mut self.board)
        } else {
            replace_routes_with_session(&mut self.board, bytes)
        }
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

    pub fn session_writer(&self, output_name: &str) -> SessionWriter {
        let pcb_output = std::path::Path::new(output_name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_pcb"));

        SessionWriter {
            parser: self.parser.clone(),
            design_name: self.design_name.clone(),
            json: has_json_extension(output_name),
            pcb: self.kicad_pcb.clone().filter(|_| pcb_output),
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

const DEFAULT_PAIR_SKEW_MM: f64 = 0.1;

pub fn diff_pairs(board: &BasicBoard, options: &RouteOptions) -> Result<Vec<DiffPair>, String> {
    options
        .pairs
        .iter()
        .map(|p| {
            for name in [&p.p, &p.n] {
                if board.rules.nets.get_by_name(name).is_empty() {
                    return Err(format!("unknown net {name}"));
                }
            }

            Ok(DiffPair {
                p: p.p.clone(),
                n: p.n.clone(),
                gap_mm: p.gap_mm,
                layer_gaps_mm: Vec::new(),
                skew_mm: p.skew_mm,
            })
        })
        .collect()
}

pub fn route_with(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    control: Option<Arc<dyn JobControl>>,
    pairs: &[DiffPair],
    skew_mm: Option<f64>,
) -> RoutingSummary {
    if pairs.is_empty() {
        return route_board_with(board, settings, control);
    }

    route_with_pairs(
        board,
        settings,
        control,
        pairs,
        skew_mm.unwrap_or(DEFAULT_PAIR_SKEW_MM),
    )
    .0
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
    pcb: Option<Arc<KiCadPcb>>,
}

impl SessionWriter {
    pub fn write(&self, board: &BasicBoard) -> Result<Vec<u8>, String> {
        if let Some(pcb) = &self.pcb {
            let session = kicad::write_json(board, Some(&self.design_name));
            let routed: kicad::KiCadBoardJson =
                serde_json::from_str(&session).map_err(|e| e.to_string())?;
            let (text, ..) = kicad::append_routing(&pcb.text, &pcb.json, &routed)?;

            Ok(text.into_bytes())
        } else if self.json {
            Ok(kicad::write_json(board, Some(&self.design_name)).into_bytes())
        } else {
            write_ses(board, &self.parser, &self.design_name).map_err(|e| e.to_string())
        }
    }
}

pub fn apply_settings(
    settings: &mut RouterSettings,
    board: &mut BasicBoard,
    entries: &[String],
) -> Result<(), String> {
    for entry in entries {
        let (key, value) = entry
            .split_once('=')
            .ok_or_else(|| format!("{entry}: expected KEY=VALUE"))?;
        let key = key.trim();
        let key = key.strip_prefix("router.").unwrap_or(key);
        let value = value.trim();

        match key {
            "max_passes" | "autorouter.max_passes" => settings.max_passes = parse(key, value)?,
            "autorouter.min_passes" => settings.min_passes = parse(key, value)?,
            "autorouter.max_threads" => settings.autoroute_max_threads = parse(key, value)?,
            "autorouter.multi_start" | "multi_start" => settings.multi_start = parse(key, value)?,
            "autorouter.stagnation_pass_limit" => {
                settings.stagnation_pass_limit = parse(key, value)?;
            }
            "autorouter.fallback_strategies" => settings.fallback_strategies = value.to_string(),
            "autorouter.ignore_net_classes" => ignore_net_classes(board, value)?,
            "autorouter.plane_as_priority" | "plane_as_priority" => {
                settings.plane_as_priority = parse(key, value)?;
            }
            "autorouter.plane_share_gap_um" | "plane_share_gap_um" => {
                settings.plane_share_gap_um = Some(parse(key, value)?);
            }
            "outline.keepout_outside" => {
                let cross = outline_flags(board).1;
                board.set_outline_keepout(parse(key, value)?, cross);
            }
            "outline.edge_pin_nets_cross" => {
                let keepout = outline_flags(board).0;
                board.set_outline_keepout(keepout, parse(key, value)?);
            }
            "enabled" | "autorouter.enabled" => settings.enabled = parse(key, value)?,
            "optimizer.enabled" => settings.optimizer_enabled = parse(key, value)?,
            "optimizer.max_threads" => settings.optimizer.max_threads = parse(key, value)?,
            "optimizer.max_passes" => settings.optimizer.max_passes = parse(key, value)?,
            "optimizer.optimization_improvement_threshold" => {
                settings.optimizer.improvement_threshold = Some(parse(key, value)?);
            }
            "fanout.enabled" => settings.fanout_enabled = parse(key, value)?,
            "fanout.max_passes" => settings.fanout_max_passes = parse(key, value)?,
            "scoring.via_costs" | "via_costs" => settings.set_via_costs(parse(key, value)?),
            "scoring.plane_via_costs" | "plane_via_costs" => {
                settings.plane_via_costs = parse(key, value)?;
            }
            "scoring.start_ripup_costs" | "start_ripup_costs" => {
                settings.start_ripup_costs = parse(key, value)?;
            }
            "vias_allowed" => settings.vias_allowed = parse(key, value)?,
            "automatic_neckdown" => settings.automatic_neckdown = parse(key, value)?,
            "neck_width_um" => settings.neck_width_um = parse(key, value)?,
            "max_bend_angle" => settings.max_bend_angle = parse(key, value)?,
            "no_neckdown_classes" => settings.no_neckdown_classes = class_names(board, value)?,
            "min_trace_width_um" => {
                let um: f64 = parse(key, value)?;
                let half = (um / board_unit_to_um(board) / 2.0).ceil() as i32;
                let current = board.rules.min_allowed_trace_half_width();
                board
                    .rules
                    .set_min_allowed_trace_half_width(current.max(half));
            }
            "copper_to_edge_clearance_um" => {
                settings.copper_to_edge_clearance_um = Some(parse(key, value)?);
            }
            "hole_clearance_um" => settings.hole_clearance_um = Some(parse(key, value)?),
            "hole_to_hole_um" => settings.hole_to_hole_um = Some(parse(key, value)?),
            "clearance_tolerance_um" => settings.clearance_tolerance_um = Some(parse(key, value)?),
            "strict_drc" => settings.strict_drc = parse(key, value)?,
            "deterministic" => settings.deterministic = parse(key, value)?,
            _ => return Err(format!("unknown setting {key}")),
        }
    }

    Ok(())
}

fn parse<T: std::str::FromStr>(key: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("{key}: invalid value {value}"))
}

fn ignore_net_classes(board: &mut BasicBoard, list: &str) -> Result<(), String> {
    let names: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    let mut i = 0;

    while i < names.len() {
        let mut joined = names[i].to_string();
        let mut found = find_net_class(board, &joined);
        let mut end = i;

        while found.is_none() && end + 1 < names.len() {
            end += 1;
            joined = format!("{joined},{}", names[end]);
            found = find_net_class(board, &joined);
        }

        let Some(id) = found else {
            let known: Vec<&str> = board
                .rules
                .net_classes
                .iter()
                .map(|(_, c)| c.name())
                .collect();

            return Err(format!(
                "unknown net class {}; known: {}",
                names[i],
                known.join(", ")
            ));
        };

        board.rules.net_classes.get_mut(id).is_ignored_by_autorouter = true;
        i = end + 1;
    }

    Ok(())
}

fn class_names(board: &mut BasicBoard, list: &str) -> Result<Vec<String>, String> {
    list.split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| {
            let id = find_net_class(board, c).ok_or_else(|| format!("unknown net class {c}"))?;

            Ok(board.rules.net_classes.get(id).name().to_string())
        })
        .collect()
}

fn find_net_class(board: &mut BasicBoard, name: &str) -> Option<usize> {
    if kicad::is_kicad_default_net_class_name(Some(name)) {
        return Some(board.rules.default_net_class());
    }

    board
        .rules
        .net_classes
        .iter()
        .find(|(_, c)| c.name().eq_ignore_ascii_case(name))
        .map(|(id, _)| id)
}

fn outline_flags(board: &BasicBoard) -> (bool, bool) {
    board
        .outline()
        .and_then(|item| item.board_outline())
        .map_or((false, false), |o| {
            (o.keepout_outside(), o.edge_pin_nets_cross())
        })
}

fn kicad_pcb(bytes: &[u8], design_name: &str) -> Result<Option<KiCadPcb>, String> {
    if !kicad::is_kicad_pcb(bytes) {
        return Ok(None);
    }

    let text = std::str::from_utf8(bytes).map_err(|e| format!("{design_name}: {e}"))?;
    let json = kicad::read_kicad_pcb(text, None, design_name)?;

    Ok(Some(KiCadPcb {
        text: text.to_string(),
        json,
    }))
}
