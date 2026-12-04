use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Instant;

use clap::Parser;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::state::{BoardEvent, BoardObservers};
use oxitrace_geometry::Point;
use oxitrace_io::{AutorouteSettings, BoardReadResult, read_board, write_ses};
use oxitrace_router::net_incompletes::{incomplete_count, maximum_connections};
use oxitrace_router::pipeline::{RoutingSummary, StopReason, route_board};
use oxitrace_router::post_load::prepare_loaded_board;
use oxitrace_router::settings::RouterSettings;

#[derive(Parser)]
#[command(name = "oxt", about = "PCB autorouter")]
struct Cli {
    #[arg(long = "input", value_name = "DSN")]
    input: PathBuf,

    #[arg(long = "output", value_name = "SES")]
    output: PathBuf,

    #[arg(long = "router.optimizer.enabled", value_name = "BOOL")]
    optimizer_enabled: Option<bool>,

    #[arg(long = "router.fanout.enabled", value_name = "BOOL")]
    fanout_enabled: Option<bool>,

    #[arg(long = "router.max_passes", value_name = "N")]
    max_passes: Option<i32>,

    #[arg(long = "router.job_timeout", value_name = "HH:MM:SS", value_parser = parse_duration)]
    job_timeout: Option<u64>,

    #[arg(long = "deterministic")]
    deterministic: bool,

    #[arg(long = "router.result_json", value_name = "JSON")]
    result_json: Option<PathBuf>,

    #[arg(long = "trace-events", value_name = "JSONL")]
    trace_events: Option<PathBuf>,
}

fn parse_duration(text: &str) -> Result<u64, String> {
    let fields: Vec<&str> = text.split(':').collect();
    let [hours, minutes, seconds] = fields[..] else {
        return Err(format!("expected HH:MM:SS, got '{text}'"));
    };
    let number = |s: &str| s.parse::<u64>().map_err(|e| format!("'{text}': {e}"));

    Ok(number(hours)? * 3600 + number(minutes)? * 60 + number(seconds)?)
}

fn freerouting_flags(args: impl Iterator<Item = String>) -> impl Iterator<Item = String> {
    args.map(|a| match a.as_str() {
        "-de" => "--input".to_string(),
        "-do" => "--output".to_string(),
        _ => a,
    })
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

fn router_settings(
    cli: &Cli,
    board: &BasicBoard,
    dsn: Option<&AutorouteSettings>,
) -> Result<RouterSettings, String> {
    if cli.fanout_enabled == Some(true) {
        return Err("--router.fanout.enabled=true is not supported yet".to_string());
    }

    let mut settings = RouterSettings::default();
    settings.set_layer_count(board.layer_count().max(0) as usize);
    settings.optimizer_enabled = cli.optimizer_enabled.unwrap_or(true);

    if let Some(dsn) = dsn {
        apply_dsn_settings(&mut settings, dsn);
    }

    if let Some(max_passes) = cli.max_passes {
        settings.max_passes = max_passes;
    }

    if let Some(seconds) = cli.job_timeout {
        settings.job_timeout_seconds = seconds;
    }

    settings.deterministic = cli.deterministic;

    Ok(settings)
}

fn run(cli: &Cli) -> Result<(), String> {
    let bytes = std::fs::read(&cli.input).map_err(|e| format!("{}: {e}", cli.input.display()))?;
    let file_name = file_name(&cli.input);
    let design_name = match file_name.rfind('.') {
        Some(dot) => &file_name[..dot],
        None => &file_name,
    };

    let (mut board, parser, dsn) = match read_board(&bytes, Some(&file_name)) {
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

    let mut settings = router_settings(cli, &board, dsn.as_ref())?;
    prepare_loaded_board(&mut board, &mut settings);
    let (events, received) = mpsc::channel();

    if cli.trace_events.is_some() {
        board.communication.observers = BoardObservers::new(events);
    }

    let started = Instant::now();
    let summary = route_board(&mut board, &settings);
    board.communication.observers = BoardObservers::default();

    if let Some(path) = &cli.trace_events {
        let lines: String = received
            .try_iter()
            .map(|e| event_line(&board, &e) + "\n")
            .collect();
        std::fs::write(path, lines).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let seconds = started.elapsed().as_secs_f64();

    let ses = write_ses(&board, &parser, design_name).map_err(|e| e.to_string())?;

    std::fs::write(&cli.output, ses).map_err(|e| format!("{}: {e}", cli.output.display()))?;

    match &cli.result_json {
        Some(path) => write_result(path, &board, &summary, seconds),
        None => Ok(()),
    }
}

fn write_result(
    path: &Path,
    board: &BasicBoard,
    summary: &RoutingSummary,
    seconds: f64,
) -> Result<(), String> {
    let final_state = match summary.stop_reason {
        Some(StopReason::TimedOut) => "TIMED_OUT",
        Some(StopReason::Cancelled) => "CANCELLED",
        _ => "COMPLETED",
    };
    let mut result = serde_json::json!({
        "final_state": final_state,
        "board_statistics": {
            "connections": {
                "maximum_count": maximum_connections(board),
                "incomplete_count": incomplete_count(board),
            },
        },
        "phases": {
            "autorouter": {
                "duration_seconds": seconds,
                "passes_completed": summary.passes,
                "strategy": summary.strategy,
            },
        },
    });

    if let Some(optimizer) = &summary.optimizer {
        result["phases"]["optimizer"] = serde_json::json!({
            "passes_completed": optimizer.passes,
            "items_optimized": optimizer.items_optimized,
        });
    }
    let text = serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?;

    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn event_line(board: &BasicBoard, event: &BoardEvent) -> String {
    match event {
        BoardEvent::New(item) => item_line("new", item),
        BoardEvent::Changed(item) => item_line("chg", item),
        BoardEvent::Deleted(id) => format!("{{\"e\":\"del\",\"id\":{id}}}"),
        BoardEvent::Attempt {
            item,
            net,
            state,
            max_id,
        } => {
            let name = board
                .rules
                .nets
                .get(*net)
                .map_or_else(|| format!("net#{net}"), |n| n.name.clone());
            let state = match state.as_str() {
                "ROUTED" | "ALREADY_CONNECTED" | "NO_UNCONNECTED_NETS" | "CONNECTED_TO_PLANE" => {
                    "OK"
                }
                other => other,
            };

            format!(
                "{{\"e\":\"attempt\",\"item\":{item},\"net\":\"{name}\",\"state\":\"{state}\",\"maxid\":{max_id}}}"
            )
        }
    }
}

fn item_line(kind: &str, item: &Item) -> String {
    let nets: Vec<String> = item.net_numbers.iter().map(i32::to_string).collect();
    let mut line = format!(
        "{{\"e\":\"{kind}\",\"id\":{},\"type\":\"{}\",\"nets\":[{}]",
        item.id,
        item.class_name(),
        nets.join(",")
    );

    match &item.kind {
        ItemKind::PolylineTrace(trace) => {
            let corners: Vec<String> = (0..trace.polyline.corner_count())
                .map(|i| point_text(&trace.polyline.corner(i)))
                .collect();
            line += &format!(
                ",\"layer\":{},\"hw\":{},\"corners\":[{}]",
                trace.layer,
                trace.half_width,
                corners.join(",")
            );
        }
        ItemKind::Via(via) => {
            line += &format!(
                ",\"center\":[{},{}],\"padstack\":{}",
                via.center.x, via.center.y, via.padstack_id
            );
        }
        _ => {}
    }

    line + "}"
}

fn point_text(point: &Point) -> String {
    match point {
        Point::Int(p) => format!("[{},{}]", p.x, p.y),
        Point::Rational(_) => {
            let p = point.to_float();

            format!("\"{:.3},{:.3}\"", p.x, p.y)
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

fn main() -> ExitCode {
    let cli = Cli::parse_from(freerouting_flags(std::env::args()));

    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("oxt: {e}");
            ExitCode::FAILURE
        }
    }
}
