use std::sync::Arc;

use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_io::{
    AutorouteSettings, BoardReadResult, ParserInfo, RulesAutorouteSettings, RulesLayerSettings,
    kicad, read_board, read_rules, read_rules_router_settings, replace_routes_with_session,
    write_dsn, write_rules, write_scr, write_ses,
};
use oxitrace_protocol::RouteOptions;
use oxitrace_router::diffpair::{DiffPair, route_with_pairs};
use oxitrace_router::pipeline::{JobControl, RoutingSummary, route_board_with};
use oxitrace_router::post_load::{prepare_loaded_board, prepare_loaded_kicad_board};
use oxitrace_router::settings::{OptimizerPatience, RouterSettings, TimeLimitMode};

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
        let extension = |name: &str| {
            std::path::Path::new(output_name)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(name))
        };
        let format = if extension("kicad_pcb") && self.kicad_pcb.is_some() {
            OutputFormat::KiCadPcb
        } else if has_json_extension(output_name) {
            OutputFormat::Json
        } else if extension("dsn") {
            OutputFormat::Dsn
        } else if extension("scr") {
            OutputFormat::Scr
        } else if extension("rules") {
            OutputFormat::Rules
        } else {
            OutputFormat::Ses
        };
        let settings = &self.settings;

        SessionWriter {
            parser: self.parser.clone(),
            design_name: self.design_name.clone(),
            format,
            pcb: self.kicad_pcb.clone(),
            rules: RulesAutorouteSettings {
                run_router: settings.enabled,
                run_optimizer: settings.optimizer_enabled,
                vias_allowed: settings.vias_allowed,
                via_costs: settings.via_costs,
                plane_via_costs: settings.plane_via_costs,
                start_ripup_costs: settings.start_ripup_costs,
                layers: (0..settings.layer_count())
                    .map(|layer| RulesLayerSettings {
                        active: settings.layer_active(layer),
                        preferred_direction_is_horizontal: settings
                            .preferred_direction_is_horizontal(layer),
                        preferred_direction_trace_costs: settings
                            .preferred_direction_trace_costs(layer),
                        against_preferred_direction_trace_costs: settings
                            .against_preferred_direction_trace_costs(layer),
                    })
                    .collect(),
            },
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
    settings.optimizer_enabled = dsn.run_optimizer;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputFormat {
    Ses,
    Json,
    KiCadPcb,
    Dsn,
    Scr,
    Rules,
}

pub struct SessionWriter {
    parser: ParserInfo,
    design_name: String,
    format: OutputFormat,
    pcb: Option<Arc<KiCadPcb>>,
    rules: RulesAutorouteSettings,
}

impl SessionWriter {
    pub fn write(&self, board: &BasicBoard) -> Result<Vec<u8>, String> {
        let ses = || write_ses(board, &self.parser, &self.design_name).map_err(|e| e.to_string());

        match (self.format, &self.pcb) {
            (OutputFormat::KiCadPcb, Some(pcb)) => {
                let session = kicad::write_json(board, Some(&self.design_name));
                let routed: kicad::KiCadBoardJson =
                    serde_json::from_str(&session).map_err(|e| e.to_string())?;
                let (text, ..) = kicad::append_routing(&pcb.text, &pcb.json, &routed)?;

                Ok(text.into_bytes())
            }
            (OutputFormat::Json, _) => {
                Ok(kicad::write_json(board, Some(&self.design_name)).into_bytes())
            }
            (OutputFormat::Dsn, _) => Ok(write_dsn(board, &self.parser, &self.design_name, false)),
            (OutputFormat::Rules, _) => Ok(write_rules(
                board,
                &self.parser,
                Some(&self.rules),
                &self.design_name,
            )),
            (OutputFormat::Scr, _) => write_scr(&ses()?, board)
                .ok_or_else(|| "the board cannot be written as a Fusion script".to_string()),
            _ => ses(),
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
            "max_threads" => {
                let ceiling: usize = parse(key, value)?;

                if ceiling > 0 {
                    let cap = |current: usize| {
                        if current == 0 {
                            ceiling
                        } else {
                            current.min(ceiling)
                        }
                    };
                    settings.autoroute_max_threads = cap(settings.autoroute_max_threads);
                    settings.optimizer.max_threads = cap(settings.optimizer.max_threads);
                }
            }
            "optimizer.item_selection_strategy" => {
                settings.optimizer.prioritized = match value.to_ascii_lowercase().as_str() {
                    "sequential" => false,
                    "prioritized" => true,
                    _ => return Err(format!("{key}: expected sequential or prioritized")),
                };
            }
            "optimizer.patience" => {
                settings.optimizer.patience = match value.to_ascii_lowercase().as_str() {
                    "balanced" => OptimizerPatience::Balanced,
                    "patient" => OptimizerPatience::Patient,
                    "exhaustive" => OptimizerPatience::Exhaustive,
                    _ => return Err(format!("{key}: expected balanced, patient or exhaustive")),
                };
            }
            "optimizer.max_items" => settings.optimizer.max_items = parse(key, value)?,
            "optimizer.enable_preflight_guards" => {
                settings.optimizer.enable_preflight_guards = parse(key, value)?;
            }
            "optimizer.max_consecutive_failures" => {
                settings.optimizer.max_consecutive_failures = Some(parse(key, value)?);
            }
            "optimizer.max_consecutive_failures_pass1" => {
                settings.optimizer.max_consecutive_failures_pass1 = Some(parse(key, value)?);
            }
            "optimizer.additional_ripup_cost_factor_at_start" => {
                settings.optimizer.additional_ripup_cost_factor_at_start = parse(key, value)?;
            }
            "optimizer.keep_increased_ripup_costs" => {
                settings.optimizer.keep_increased_ripup_costs = parse(key, value)?;
            }
            "optimizer.step_slide_enabled" => {
                settings.optimizer.step_slide_enabled = parse(key, value)?;
            }
            "optimizer.trace_ripup_cost_factor" => {
                settings.optimizer.trace_ripup_cost_factor = parse(key, value)?;
            }
            "optimizer.max_autoroute_passes" => {
                settings.optimizer.max_autoroute_passes = parse(key, value)?;
            }
            "autorouter.item_order_seed" => settings.item_order_seed = Some(parse(key, value)?),
            "autorouter.priority_via_costs" => {
                settings.priority_via_costs = Some(parse(key, value)?);
            }
            "autorouter.start_necked" => settings.start_necked = parse(key, value)?,
            "autorouter.smd_net_via_cost_factor" => {
                settings.smd_net_via_cost_factor = Some(parse(key, value)?);
            }
            "autorouter.residual_repair_max_open" => {
                settings.residual_repair_max_open = parse(key, value)?;
            }
            "autorouter.via_in_pad" => settings.via_in_pad = Some(parse(key, value)?),
            "autorouter.via_touching_pad" => settings.via_touching_pad = Some(parse(key, value)?),
            "autorouter.via_centre_of_gravity" => {
                settings.via_centre_of_gravity = Some(parse(key, value)?);
            }
            "autorouter.fanout_via_pad_gap" => {
                settings.fanout_via_pad_gap = Some(parse(key, value)?);
            }
            "autorouter.ball_escape_order" => settings.ball_escape_order = value.to_string(),
            "autorouter.exit_stubs" => settings.exit_stubs = parse(key, value)?,
            "fanout.min_escape_length_mm" => {
                settings.fanout_min_escape_length_mm = Some(parse(key, value)?);
            }
            "fanout.max_escape_length_mm" => {
                settings.fanout_max_escape_length_mm = Some(parse(key, value)?);
            }
            "fanout.max_milliseconds_per_pin" => {
                settings.fanout_max_milliseconds_per_pin = parse(key, value)?;
            }
            "fanout.ripup_allowed" => settings.fanout_ripup_allowed = parse(key, value)?,
            "fanout.pin_sorting_order" => settings.fanout_pin_sorting_order = value.to_string(),
            "fanout.max_items" => settings.fanout_max_items = parse(key, value)?,
            "fanout.fallback_to_board_vias" => {
                settings.fanout_fallback_to_board_vias = parse(key, value)?;
            }
            "fanout.retry_without_escape_window" => {
                settings.fanout_retry_without_escape_window = parse(key, value)?;
            }
            "fanout.strategy" => settings.fanout_strategy = value.to_string(),
            "fanout.two_layer_bga" => settings.fanout_two_layer_bga = value.to_string(),
            "fanout.bga_escape_enabled" => settings.fanout_bga_escape_enabled = parse(key, value)?,
            "plane_nets" => {
                settings.plane_nets = value
                    .split(',')
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            "plane_as_obstacle" => settings.plane_as_obstacle = Some(parse(key, value)?),
            "exact_copper" => settings.exact_copper = Some(parse(key, value)?),
            "trace_pull_tight_accuracy" => settings.trace_pull_tight_accuracy = parse(key, value)?,
            "time_limit_mode" => {
                let factor = match settings.time_limit_mode {
                    Some(TimeLimitMode::Count(factor)) => factor,
                    _ => 10,
                };
                settings.time_limit_mode = Some(match value.to_ascii_lowercase().as_str() {
                    "wall" => TimeLimitMode::Wall,
                    "count" => TimeLimitMode::Count(factor),
                    "disabled" => TimeLimitMode::Disabled,
                    _ => return Err(format!("{key}: expected wall, count or disabled")),
                });
            }
            "time_limit_factor" => {
                settings.time_limit_mode = Some(TimeLimitMode::Count(parse(key, value)?));
            }
            "autorouter.nets" => select_nets(board, key, value, true)?,
            "autorouter.skip_nets" => select_nets(board, key, value, false)?,
            "layers.routable" => {
                for (layer, flag) in layer_values::<bool>(settings, key, value)? {
                    settings.set_layer_active(layer, flag);
                }
            }
            "layers.preferred_direction_horizontal" => {
                for (layer, flag) in layer_values::<bool>(settings, key, value)? {
                    settings.set_preferred_direction_is_horizontal(layer, flag);
                }
            }
            "optimizer.optimization_improvement_threshold" | "optimizer.improvement_threshold" => {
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

fn select_nets(board: &mut BasicBoard, key: &str, list: &str, only: bool) -> Result<(), String> {
    let names: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();

    if let Some(missing) = names
        .iter()
        .find(|name| board.rules.nets.get_by_name(name).is_empty())
    {
        return Err(format!("{key}: no net named {missing}"));
    }

    for number in 1..=board.rules.nets.max_net_number() {
        let Some(net) = board.rules.nets.get_mut(number) else {
            continue;
        };
        let listed = names.contains(&net.name.as_str());

        if listed != only {
            net.set_ignored_by_autorouter(true);
        }
    }

    Ok(())
}

fn layer_values<T: std::str::FromStr>(
    settings: &RouterSettings,
    key: &str,
    value: &str,
) -> Result<Vec<(usize, T)>, String> {
    let values: Vec<&str> = value.split(',').map(str::trim).collect();

    if values.len() != settings.layer_count() {
        return Err(format!(
            "{key}: expected {} values, one per layer, got {}",
            settings.layer_count(),
            values.len()
        ));
    }

    values
        .into_iter()
        .enumerate()
        .map(|(layer, v)| parse(key, v).map(|v| (layer, v)))
        .collect()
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
