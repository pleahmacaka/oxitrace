use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::state::{BoardEvent, BoardObservers};
use std::sync::Arc;

use oxitrace_analytics::{AnalyticsSink, JsonlSink, NullSink, default_data_dir};
use oxitrace_board::drc::all_clearance_violations;
use oxitrace_daemon::{Client, Endpoint, serve_with_analytics};
use oxitrace_geometry::Point;
use oxitrace_io::kicad::KiCadProject;
use oxitrace_protocol::{
    JobId, JobInfo, JobState, Request, Response, ReturnPathSummary, RouteOptions, SessionId,
    ViolationSummary,
};
use oxitrace_router::diffpair::{DiffPair, PairResult, parse_pairs_file, route_with_pairs};
use oxitrace_router::drc_report::kicad_drc_report;
use oxitrace_router::impedance::{self, Stackup, geometry};
use oxitrace_router::net_incompletes::{incomplete_count, maximum_connections};
use oxitrace_router::pipeline::{JobControl, RoutePhase, RoutingSummary, StopReason};
use oxitrace_router::plane_gaps::avoid_plane_gaps;
use oxitrace_router::tune::{
    Measure, TuneGroup, parse_layer_heights, parse_tune_file, reserve_room, tune,
};
use oxitrace_scheduler::{
    DEFAULT_RETURN_VIA_DISTANCE_MM, LoadedBoard, SchedulerConfig, SessionWriter, check_return_path,
    si_nets, unrouted_connections, zone_island_summaries,
};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
#[command(
    name = "oxt",
    about = "PCB autorouter",
    version,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    #[arg(long = "input", value_name = "DSN|JSON", required = true)]
    input: Option<PathBuf>,

    #[arg(
        long = "output",
        value_name = "SES|JSON",
        required_unless_present = "drc"
    )]
    output: Option<PathBuf>,

    #[command(flatten)]
    route: RouteArgs,

    #[arg(long = "max-time", value_name = "SECONDS")]
    max_time: Option<f64>,

    #[arg(long = "initial-session", value_name = "SES|JSON")]
    initial_session: Option<PathBuf>,

    #[arg(long, value_name = "JSON")]
    report: Option<PathBuf>,

    #[arg(long, requires = "report")]
    diagnose: bool,

    #[arg(long, value_name = "FILE")]
    tune: Option<PathBuf>,

    #[arg(long = "layer-heights", value_name = "MM,..")]
    layer_heights: Option<String>,

    #[arg(long = "layer-delays", value_name = "PS_PER_MM,..")]
    layer_delays: Option<String>,

    #[arg(long = "si-nets", value_name = "PATTERN,..")]
    si_nets: Option<String>,

    #[arg(long = "avoid-plane-gaps", requires = "si_nets")]
    avoid_plane_gaps: bool,

    #[arg(long = "return-vias", value_name = "NET")]
    return_vias: Option<String>,

    #[arg(long = "return-via-distance", value_name = "MM", default_value_t = DEFAULT_RETURN_VIA_DISTANCE_MM)]
    return_via_distance: f64,

    #[arg(long, value_name = "FILE")]
    pairs: Option<PathBuf>,

    #[arg(long = "pair-skew", value_name = "MM", default_value_t = 0.1)]
    pair_skew: f64,

    #[arg(long = "router.result_json", value_name = "JSON")]
    result_json: Option<PathBuf>,

    #[arg(long = "trace-events", value_name = "JSONL")]
    trace_events: Option<PathBuf>,

    #[arg(long, value_name = "RULES")]
    rules: Option<PathBuf>,

    #[arg(long = "also-output", value_name = "SES|DSN|SCR|RULES|JSON")]
    also_output: Vec<PathBuf>,

    #[arg(long = "kicad-rules", value_name = "KICAD_PRO|KICAD_DRU")]
    kicad_rules: Vec<PathBuf>,

    #[arg(long, value_name = "JSON", num_args = 0..=1)]
    drc: Option<Option<PathBuf>>,

    #[arg(
        long = "progress-format",
        value_name = "none|ndjson",
        default_value = "none"
    )]
    progress_format: String,
}

#[derive(Args, Clone)]
struct RouteArgs {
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

    #[arg(long = "router.optimizer.max_threads", value_name = "N")]
    optimizer_threads: Option<usize>,

    #[arg(long = "router.autorouter.max_threads", value_name = "N")]
    autoroute_threads: Option<usize>,

    #[arg(long = "set", value_name = "KEY=VALUE")]
    settings: Vec<String>,
}

impl RouteArgs {
    fn options(&self) -> RouteOptions {
        RouteOptions {
            optimizer_enabled: self.optimizer_enabled,
            fanout_enabled: self.fanout_enabled,
            max_passes: self.max_passes,
            job_timeout_seconds: self.job_timeout,
            deterministic: self.deterministic,
            optimizer_threads: self.optimizer_threads,
            autoroute_threads: self.autoroute_threads,
            settings: self.settings.clone(),
            ..Default::default()
        }
    }
}

#[derive(Args, Clone)]
struct ClientArgs {
    #[arg(long, value_name = "NAME|tcp:ADDR", default_value_t = Endpoint::default())]
    endpoint: Endpoint,
}

#[derive(Subcommand)]
enum Command {
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    Submit {
        dsn: PathBuf,

        #[arg(long = "out", value_name = "SES")]
        out: Option<PathBuf>,

        #[arg(long)]
        view: bool,

        #[command(flatten)]
        route: RouteArgs,

        #[command(flatten)]
        client: ClientArgs,
    },
    Jobs {
        #[command(flatten)]
        client: ClientArgs,
    },
    Status {
        id: JobId,

        #[command(flatten)]
        client: ClientArgs,
    },
    Cancel {
        id: JobId,

        #[command(flatten)]
        client: ClientArgs,
    },
    Pause {
        id: JobId,

        #[command(flatten)]
        client: ClientArgs,
    },
    Resume {
        id: JobId,

        #[command(flatten)]
        client: ClientArgs,
    },
    Result {
        id: JobId,

        #[arg(short = 'o', long = "output", value_name = "SES")]
        output: PathBuf,

        #[command(flatten)]
        client: ClientArgs,
    },
    Events {
        id: JobId,

        #[command(flatten)]
        client: ClientArgs,
    },
    View {
        job: Option<JobId>,

        #[arg(long, value_name = "ID", conflicts_with = "job")]
        session: Option<SessionId>,

        #[command(flatten)]
        client: ClientArgs,
    },
    Edit {
        dsn: PathBuf,

        #[arg(long = "out", value_name = "SES")]
        out: Option<PathBuf>,

        #[command(flatten)]
        route: RouteArgs,

        #[command(flatten)]
        client: ClientArgs,
    },
    Mcp {
        #[arg(long, value_name = "ADDR")]
        http: Option<SocketAddr>,

        #[command(flatten)]
        client: ClientArgs,
    },
    Api {
        #[arg(long, value_name = "ADDR", default_value = "127.0.0.1:37864")]
        addr: SocketAddr,

        #[command(flatten)]
        client: ClientArgs,
    },
    Impedance(ImpedanceArgs),
}

#[derive(Args)]
struct ImpedanceArgs {
    #[arg(long)]
    er: f64,

    #[arg(long, value_name = "MM", conflicts_with_all = ["above", "below"])]
    height: Option<f64>,

    #[arg(long, value_name = "MM", requires = "below")]
    above: Option<f64>,

    #[arg(long, value_name = "MM", requires = "above")]
    below: Option<f64>,

    #[arg(long, value_name = "MM", default_value_t = 0.035)]
    thickness: f64,

    #[arg(long, value_name = "OHMS")]
    ohms: Option<f64>,

    #[arg(long, value_name = "OHMS")]
    diff: Option<f64>,

    #[arg(long, value_name = "MM")]
    width: Option<f64>,

    #[arg(long, value_name = "MM")]
    gap: Option<f64>,
}

#[derive(Args, Clone, Default)]
struct AnalyticsArgs {
    #[arg(long = "data-dir", value_name = "DIR")]
    data_dir: Option<PathBuf>,

    #[arg(long = "no-analytics")]
    no_analytics: bool,
}

impl AnalyticsArgs {
    fn daemon_args(&self) -> Vec<String> {
        let mut args = Vec::new();

        if let Some(dir) = &self.data_dir {
            args.push("--data-dir".to_string());
            args.push(dir.display().to_string());
        }

        if self.no_analytics {
            args.push("--no-analytics".to_string());
        }

        args
    }

    fn sink(&self) -> Result<Arc<dyn AnalyticsSink>, String> {
        if self.no_analytics {
            return Ok(Arc::new(NullSink));
        }

        let Some(dir) = self.data_dir.clone().or_else(default_data_dir) else {
            return Ok(Arc::new(NullSink));
        };
        let sink = JsonlSink::new(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;

        Ok(Arc::new(sink))
    }
}

#[derive(Subcommand)]
enum DaemonAction {
    Start {
        #[arg(long, value_name = "ADDR")]
        tcp: Option<SocketAddr>,

        #[command(flatten)]
        analytics: AnalyticsArgs,

        #[command(flatten)]
        client: ClientArgs,
    },
    Run {
        #[arg(long, value_name = "ADDR")]
        tcp: Option<SocketAddr>,

        #[arg(long = "max-jobs", value_name = "N")]
        max_jobs: Option<usize>,

        #[command(flatten)]
        analytics: AnalyticsArgs,

        #[command(flatten)]
        client: ClientArgs,
    },
    Stop {
        #[command(flatten)]
        client: ClientArgs,
    },
    Status {
        #[command(flatten)]
        client: ClientArgs,
    },
}

fn parse_duration(text: &str) -> Result<u64, String> {
    let fields: Vec<&str> = text.split(':').collect();
    let [hours, minutes, seconds] = fields[..] else {
        return Err(format!("expected HH:MM:SS, got '{text}'"));
    };
    let number = |s: &str| s.parse::<u64>().map_err(|e| format!("'{text}': {e}"));

    Ok(number(hours)? * 3600 + number(minutes)? * 60 + number(seconds)?)
}

const CLAP_ROUTER_FLAGS: [&str; 7] = [
    "optimizer.enabled",
    "fanout.enabled",
    "max_passes",
    "job_timeout",
    "optimizer.max_threads",
    "autorouter.max_threads",
    "result_json",
];

const IGNORED_VALUE_FLAGS: [&str; 7] = ["-host", "-l", "-dct", "-ll", "-us", "-hr", "-di"];

const IGNORED_FLAGS: [&str; 4] = ["-dl", "-im", "-da", "-help"];

const CANDIDATE_COST_RATIO: u32 = 20;
const MIN_CANDIDATE_INTERVAL: Duration = Duration::from_millis(20);

const IGNORED_SETTING_PREFIXES: [&str; 8] = [
    "--gui.",
    "--logging.",
    "--debug.",
    "--api_server.",
    "--usage_and_diagnostic_data.",
    "--feature_flags.",
    "--user_data_path",
    "--profile.",
];

fn flag_value(args: &mut std::iter::Peekable<impl Iterator<Item = String>>) -> Option<String> {
    args.next_if(|next| !next.starts_with('-'))
}

const DESIGN_EXTENSIONS: &[&str] = &[
    "dsn",
    "json",
    "ses",
    "rules",
    "kicad_dru",
    "kicad_pro",
    "kicad_pcb",
];
const OUTPUT_EXTENSIONS: &[&str] = &[
    "ses",
    "dsn",
    "scr",
    "rules",
    "json",
    "drc",
    "frb",
    "kicad_pcb",
];

fn file_list(
    args: &mut std::iter::Peekable<impl Iterator<Item = String>>,
    extensions: &[&str],
) -> Vec<String> {
    let mut files = Vec::new();

    while let Some(value) = flag_value(args) {
        let value = value.trim();
        let known = |part: &str| extensions.iter().any(|e| extension_is(part, e));
        let joined = !Path::new(value).exists() && value.split('+').all(|p| known(p.trim()));

        if joined {
            files.extend(value.split('+').map(|p| p.trim().to_string()));
        } else if !value.is_empty() {
            files.push(value.to_string());
        }
    }

    files
}

fn design_inputs(parts: Vec<String>) -> Vec<String> {
    let has_dsn = parts.iter().any(|p| extension_is(p, "dsn"));
    let mut result = Vec::new();

    for part in parts {
        let flag = if extension_is(&part, "ses") {
            "--initial-session"
        } else if extension_is(&part, "rules") {
            "--rules"
        } else if has_dsn
            && ["kicad_dru", "kicad_pro", "kicad_pcb"]
                .iter()
                .any(|e| extension_is(&part, e))
        {
            "--kicad-rules"
        } else {
            "--input"
        };

        result.extend([flag.to_string(), part]);
    }

    result
}

fn extension_is(path: &str, extension: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

fn percent(value: Option<String>) -> Option<String> {
    let value = value?;

    Some(match value.parse::<f32>() {
        Ok(v) if v > 0.0 && v < 1.0 => (v * 100.0).to_string(),
        _ => value,
    })
}

fn freerouting_flags(args: impl Iterator<Item = String>) -> Vec<String> {
    let mut args = args.peekable();
    let mut result = Vec::new();

    while let Some(a) = args.next() {
        let setting = |key: &str, value: Option<String>| {
            [
                "--set".to_string(),
                format!("{key}={}", value.unwrap_or_default()),
            ]
        };

        match a.as_str() {
            "-de" => result.extend(design_inputs(file_list(&mut args, DESIGN_EXTENSIONS))),
            "-do" => {
                for (i, part) in file_list(&mut args, OUTPUT_EXTENSIONS)
                    .into_iter()
                    .enumerate()
                {
                    let flag = if i == 0 { "--output" } else { "--also-output" };
                    result.extend([flag.to_string(), part]);
                }
            }
            "-dr" => {
                if let Some(value) = flag_value(&mut args) {
                    result.extend(["--rules".to_string(), value]);
                }
            }
            "-drc" => {
                result.push("--drc".to_string());
                result.extend(flag_value(&mut args));
            }
            "-mp" => result.push("--router.max_passes".to_string()),
            "-mt" => result.push("--router.optimizer.max_threads".to_string()),
            "-spl" => result.extend(setting(
                "autorouter.stagnation_pass_limit",
                flag_value(&mut args),
            )),
            "-oit" => result.extend(setting(
                "optimizer.optimization_improvement_threshold",
                percent(flag_value(&mut args)),
            )),
            "-is" => {
                let strategy = flag_value(&mut args).map(|v| {
                    if v.trim().to_ascii_lowercase().starts_with("prio") {
                        "prioritized".to_string()
                    } else {
                        "sequential".to_string()
                    }
                });
                result.extend(setting("optimizer.item_selection_strategy", strategy));
            }
            "-inc" => result.extend(setting("autorouter.ignore_net_classes", args.next())),
            "--multi-start" => result.extend(setting("multi_start", args.next())),
            "--parity" | "--no-enhancements" => result.push("--deterministic".to_string()),
            "--no-time-limits" => {
                result.extend(setting("time_limit_mode", Some("disabled".to_string())))
            }
            "-v" => {}
            "--nets" => result.extend(setting("autorouter.nets", args.next())),
            "--skip-nets" => result.extend(setting("autorouter.skip_nets", args.next())),
            "--no-neckdown-classes" => {
                result.extend(setting("no_neckdown_classes", args.next()));
            }
            _ if IGNORED_VALUE_FLAGS.contains(&a.as_str()) => {
                flag_value(&mut args);
            }
            _ if IGNORED_FLAGS.contains(&a.as_str()) => {}
            _ if IGNORED_SETTING_PREFIXES.iter().any(|p| a.starts_with(p)) => {}
            _ if a.starts_with("--cli.progress_format=") => {
                result.push(a.replacen("--cli.progress_format=", "--progress-format=", 1));
            }
            _ if a.starts_with("--time-limit-mode=") => {
                result.extend(setting(
                    "time_limit_mode",
                    a.split_once('=').map(|(_, v)| v.to_string()),
                ));
            }
            _ if a.starts_with("--time-limit-factor=") => {
                result.extend(setting(
                    "time_limit_factor",
                    a.split_once('=').map(|(_, v)| v.to_string()),
                ));
            }
            _ if a.starts_with("--optimizer-mode=") => {
                let threads = match a.split_once('=').map(|(_, v)| v) {
                    Some("java-compat") => "1",
                    _ => "0",
                };
                result.extend(setting("optimizer.max_threads", Some(threads.to_string())));
            }
            _ if a.starts_with("--multi-start=") => {
                result.extend(setting(
                    "multi_start",
                    a.split_once('=').map(|(_, v)| v.to_string()),
                ));
            }
            _ => match a.strip_prefix("--router.") {
                Some(rest) => {
                    let (key, value) = match rest.split_once('=') {
                        Some((key, value)) => (key, Some(value.to_string())),
                        None => (rest, None),
                    };

                    if CLAP_ROUTER_FLAGS.contains(&key) {
                        result.push(a.clone());
                    } else {
                        let value = value.or_else(|| args.next());
                        result.extend(setting(key, value));
                    }
                }
                None => result.push(a),
            },
        }
    }

    result
}

fn load_input(cli: &Cli, input: &Path) -> Result<LoadedBoard, String> {
    let bytes = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let rules = match &cli.rules {
        Some(path) => Some(std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?),
        None => std::fs::read(input.with_extension("rules")).ok(),
    };
    let mut options = cli.route.options();
    options.settings = kicad_rule_settings(&cli.kicad_rules)?
        .into_iter()
        .chain(options.settings)
        .collect();
    let mut loaded =
        LoadedBoard::load_with_rules(&bytes, &file_name(input), rules.as_deref(), &options)?;
    if let Some(path) = &cli.initial_session {
        let session = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        loaded
            .import_session(&session)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }

    Ok(loaded)
}

fn drc_once(cli: &Cli, input: &Path) -> Result<(), String> {
    let loaded = load_input(cli, input)?;
    let report = kicad_drc_report(
        &loaded.board,
        &file_name(input),
        "mm",
        &format!("oxitrace {}", env!("CARGO_PKG_VERSION")),
    );
    let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;

    match cli.drc.as_ref().and_then(Option::as_ref) {
        Some(path) => std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display())),
        None => {
            println!("{text}");

            Ok(())
        }
    }
}

fn route_once(cli: &Cli, input: &Path, output: &Path) -> Result<(), String> {
    let mut loaded = load_input(cli, input)?;

    let (events, received) = mpsc::channel();

    if cli.trace_events.is_some() {
        loaded.board.communication.observers = BoardObservers::new(events);
    }

    let started = Instant::now();
    let progress = Arc::new(Progress {
        started,
        stop: interrupt_flag(),
        deadline: cli
            .max_time
            .map(|s| started + Duration::from_secs_f64(s.max(0.0))),
        writer: loaded.session_writer(&file_name(output)),
        output: output.to_path_buf(),
        best: Mutex::new(i32::MAX),
        next_candidate: Mutex::new(started),
        ndjson: match cli.progress_format.as_str() {
            "none" => false,
            "ndjson" => true,
            other => {
                return Err(format!(
                    "--progress-format: expected none or ndjson, got {other}"
                ));
            }
        },
    });
    let tune_groups = cli
        .tune
        .as_deref()
        .map(|path| {
            std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| parse_tune_file(&text))
                .map_err(|e| format!("{}: {e}", path.display()))
        })
        .transpose()?;
    let reservation = tune_groups
        .as_deref()
        .map(|groups| reserve_room(&mut loaded.board, groups));
    let pairs = match &cli.pairs {
        Some(path) => read_pairs(&loaded.board, path)?,
        None => Vec::new(),
    };
    let (summary, paired) = if pairs.is_empty() {
        (loaded.route(Some(progress.clone())), Vec::new())
    } else {
        route_with_pairs(
            &mut loaded.board,
            &loaded.settings,
            Some(progress.clone()),
            &pairs,
            cli.pair_skew,
        )
    };
    eprintln!(
        "{:9.3}s done: {} unrouted, strategy {}",
        started.elapsed().as_secs_f64(),
        incomplete_count(&loaded.board),
        summary.strategy.as_deref().unwrap_or("default"),
    );
    let paired: Vec<serde_json::Value> = paired.iter().map(pair_line).collect();
    if let Some(reservation) = reservation {
        reservation.release(&mut loaded.board);
    }

    if cli.avoid_plane_gaps {
        let nets = si_nets(&loaded.board, &si_patterns(cli));
        let moved = avoid_plane_gaps(
            &mut loaded.board,
            &loaded.settings,
            &nets,
            cli.return_via_distance,
        );
        eprintln!("plane gaps: rerouted {moved} nets off gaps and splits");
    }

    let tuned = match &tune_groups {
        Some(groups) => tune_lengths(&mut loaded.board, groups, cli)?,
        None => Vec::new(),
    };
    let return_path = return_path_check(&mut loaded.board, cli)?;
    loaded.board.communication.observers = BoardObservers::default();

    if let Some(path) = &cli.trace_events {
        let lines: String = received
            .try_iter()
            .map(|e| event_line(&loaded.board, &e) + "\n")
            .collect();
        std::fs::write(path, lines).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let seconds = started.elapsed().as_secs_f64();

    let result = progress.writer.write(&loaded.board)?;
    std::fs::write(output, result).map_err(|e| format!("{}: {e}", output.display()))?;

    for extra in &cli.also_output {
        let bytes = loaded
            .session_writer(&file_name(extra))
            .write(&loaded.board)?;
        std::fs::write(extra, bytes).map_err(|e| format!("{}: {e}", extra.display()))?;
    }
    copy_project_files(input, output)?;

    if let Some(path) = &cli.result_json {
        write_json(path, &result_value(&loaded.board, &summary, seconds))?;
    }

    if let Some(path) = &cli.report {
        let mut report = result_value(&loaded.board, &summary, seconds);
        let (total, connections) =
            unrouted_connections(&loaded.board, &loaded.settings, usize::MAX, cli.diagnose);
        let violations: Vec<ViolationSummary> = all_clearance_violations(&loaded.board)
            .iter()
            .map(|v| ViolationSummary {
                items: [v.first_item.id, v.second_item.id],
                layer: v.layer,
                expected_clearance: v.expected_clearance,
                actual_clearance: v.actual_clearance,
            })
            .collect();
        report["unrouted"] = serde_json::json!({ "total": total, "connections": connections });
        report["violations"] = serde_json::json!(violations);
        report["zone_islands"] = serde_json::json!(zone_island_summaries(&loaded.board));
        report["tune"] = serde_json::json!(tuned);
        report["pairs"] = serde_json::json!(paired);

        if let Some(return_path) = &return_path {
            report["return_path"] = serde_json::json!(return_path);
        }
        write_json(path, &report)?;
    }

    Ok(())
}

fn result_value(board: &BasicBoard, summary: &RoutingSummary, seconds: f64) -> serde_json::Value {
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
    result
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;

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

fn copy_project_files(input: &Path, output: &Path) -> Result<(), String> {
    let is_pcb = |p: &Path| {
        p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_pcb"))
    };

    if !is_pcb(input) || !is_pcb(output) {
        return Ok(());
    }

    for extension in ["kicad_pro", "kicad_dru"] {
        let from = input.with_extension(extension);
        let to = output.with_extension(extension);

        if from.is_file() && !to.exists() {
            std::fs::copy(&from, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
    }

    Ok(())
}

fn kicad_rule_settings(paths: &[PathBuf]) -> Result<Vec<String>, String> {
    let Some(first) = paths.first() else {
        return Ok(Vec::new());
    };
    let mut project = KiCadProject::from_board_setup(&file_name(first), None);
    let mut ordered: Vec<&PathBuf> = paths.iter().collect();
    ordered.sort_by_key(|p| {
        !p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_pro"))
    });

    for path in ordered {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let is = |extension: &str| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(extension))
        };

        if is("kicad_pro") {
            let parsed = KiCadProject::parse(&text, &file_name(path))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            project = parsed;
        } else if is("kicad_dru") {
            project
                .add_custom_rules(&text)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        } else {
            eprintln!(
                "oxt: {}: only .kicad_pro and .kicad_dru rules are read with a DSN",
                path.display()
            );
        }
    }

    let mut settings = vec![
        format!(
            "copper_to_edge_clearance_um={}",
            project.copper_edge_clearance_um()
        ),
        format!("hole_clearance_um={}", project.hole_clearance_um()),
    ];

    if let Some(width) = project.narrowest_trace_width_um() {
        settings.push(format!("min_trace_width_um={width}"));
    }

    Ok(settings)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

fn connect(client: &ClientArgs) -> Result<Client, String> {
    Client::connect(&client.endpoint)
        .map_err(|e| format!("cannot reach the daemon at {}: {e}", client.endpoint))
}

fn call(client: &ClientArgs, request: &Request) -> Result<Response, String> {
    match connect(client)?.request(request) {
        Ok(Response::Error { message }) => Err(message),
        Ok(response) => Ok(response),
        Err(e) => Err(e.to_string()),
    }
}

fn job_info(client: &ClientArgs, request: &Request) -> Result<JobInfo, String> {
    match call(client, request)? {
        Response::Job { job } => Ok(job),
        other => Err(format!("unexpected response {other:?}")),
    }
}

fn state_name(state: JobState) -> String {
    format!("{state:?}").to_lowercase()
}

fn print_job(job: &JobInfo) -> Result<(), String> {
    let text = serde_json::to_string_pretty(job).map_err(|e| e.to_string())?;
    println!("{text}");

    Ok(())
}

fn follow(client: &ClientArgs, id: JobId, mut on_event: impl FnMut(&str)) -> Result<(), String> {
    let mut connection = connect(client)?;

    match connection.request(&Request::Subscribe { job: id }) {
        Ok(Response::Subscribed { .. }) => {}
        Ok(Response::Error { message }) => return Err(message),
        Ok(other) => return Err(format!("unexpected response {other:?}")),
        Err(e) => return Err(e.to_string()),
    }

    while let Some(response) = connection.receive().map_err(|e| e.to_string())? {
        if let Response::Event { event } = response {
            on_event(&serde_json::to_string(&event).map_err(|e| e.to_string())?);
        }
    }

    Ok(())
}

fn latest_job(client: &ClientArgs) -> Result<JobId, String> {
    let Response::Jobs { jobs } = call(client, &Request::Jobs)? else {
        return Err("unexpected response to jobs".to_string());
    };

    jobs.iter()
        .filter(|j| !j.state.is_finished())
        .chain(&jobs)
        .map(|j| j.id)
        .max()
        .ok_or_else(|| "the daemon has no jobs".to_string())
}

fn fetch_result(client: &ClientArgs, id: JobId, output: &Path) -> Result<JobInfo, String> {
    match call(client, &Request::Result { job: id })? {
        Response::Result { job, ses } => {
            std::fs::write(output, ses).map_err(|e| format!("{}: {e}", output.display()))?;

            Ok(job)
        }
        other => Err(format!("unexpected response {other:?}")),
    }
}

fn edit(
    dsn: &Path,
    out: Option<&Path>,
    route: &RouteArgs,
    client: &ClientArgs,
) -> Result<(), String> {
    let bytes = std::fs::read(dsn).map_err(|e| format!("{}: {e}", dsn.display()))?;
    let request = Request::SessionLoad {
        file_name: file_name(dsn),
        dsn: bytes,
        options: route.options(),
    };
    let Response::Session { session, .. } = call(client, &request)? else {
        return Err("unexpected response to session load".to_string());
    };
    println!("{session}");

    let save_path = out.map_or_else(|| dsn.with_extension("ses"), Path::to_path_buf);
    show_session(client, session, save_path)
}

#[cfg(feature = "viewer")]
fn show_job(client: &ClientArgs, job: JobId) -> Result<(), String> {
    oxitrace_viewer::run(
        client.endpoint.clone(),
        oxitrace_viewer::Target::Job(job),
        None,
    );

    Ok(())
}

#[cfg(feature = "viewer")]
fn show_session(
    client: &ClientArgs,
    session: SessionId,
    save_path: impl Into<Option<PathBuf>>,
) -> Result<(), String> {
    oxitrace_viewer::run(
        client.endpoint.clone(),
        oxitrace_viewer::Target::Session(session),
        save_path.into(),
    );

    Ok(())
}

#[cfg(not(feature = "viewer"))]
fn show_job(_client: &ClientArgs, _job: JobId) -> Result<(), String> {
    Err(NO_VIEWER.to_string())
}

#[cfg(not(feature = "viewer"))]
fn show_session(
    _client: &ClientArgs,
    _session: SessionId,
    _save_path: impl Into<Option<PathBuf>>,
) -> Result<(), String> {
    Err(NO_VIEWER.to_string())
}

#[cfg(not(feature = "viewer"))]
const NO_VIEWER: &str = "this oxt build has no viewer";

fn submit(
    dsn: &Path,
    out: Option<&Path>,
    view: bool,
    route: &RouteArgs,
    client: &ClientArgs,
) -> Result<(), String> {
    let bytes = std::fs::read(dsn).map_err(|e| format!("{}: {e}", dsn.display()))?;
    let request = Request::Submit {
        file_name: file_name(dsn),
        dsn: bytes,
        options: route.options(),
    };
    let Response::Submitted { job } = call(client, &request)? else {
        return Err("unexpected response to submit".to_string());
    };
    println!("{job}");

    if view {
        show_job(client, job)?;
    }

    let Some(out) = out else {
        return Ok(());
    };
    follow(client, job, |_| {})?;
    let info = fetch_result(client, job, out)?;

    match info.state {
        JobState::Completed => Ok(()),
        state => Err(format!("job {job} ended {}", state_name(state))),
    }
}

fn ping(client: &ClientArgs) -> Option<String> {
    match Client::connect(&client.endpoint)
        .ok()?
        .request(&Request::Ping)
    {
        Ok(Response::Pong { version }) => Some(version),
        _ => None,
    }
}

fn start_daemon(
    tcp: Option<SocketAddr>,
    analytics: &AnalyticsArgs,
    client: &ClientArgs,
) -> Result<String, String> {
    if ping(client).is_some() {
        return Ok(format!("daemon already running at {}", client.endpoint));
    }

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new(exe);
    command
        .args(["daemon", "run", "--endpoint", &client.endpoint.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    if let Some(tcp) = tcp {
        command.args(["--tcp", &tcp.to_string()]);
    }

    command.args(analytics.daemon_args());

    detach(&mut command);
    command
        .spawn()
        .map_err(|e| format!("cannot start the daemon: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(10);

    while Instant::now() < deadline {
        if ping(client).is_some() {
            return Ok(format!("daemon started at {}", client.endpoint));
        }

        std::thread::sleep(Duration::from_millis(100));
    }

    Err(format!("the daemon did not answer at {}", client.endpoint))
}

#[cfg(windows)]
fn detach(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(unix)]
fn detach(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    command.process_group(0);
}

fn impedance(args: &ImpedanceArgs) -> Result<(), String> {
    let stackup = Stackup {
        geometry: geometry(args.height, args.above, args.below)?,
        permittivity: args.er,
        thickness_mm: args.thickness,
    };
    let design = stackup.design(&impedance::Target {
        width_mm: args.width,
        ohms: args.ohms,
        diff_ohms: args.diff,
        gap_mm: args.gap,
    })?;

    println!("width {:.4} mm: {:.2} ohm", design.width_mm, design.ohms);
    println!("delay {:.3} ps/mm", design.delay_ps_per_mm);

    if let (Some(gap), Some(diff)) = (design.gap_mm, design.diff_ohms) {
        println!("gap {gap:.4} mm: {diff:.2} ohm differential");
    }

    Ok(())
}

fn daemon(action: &DaemonAction) -> Result<(), String> {
    match action {
        DaemonAction::Start {
            tcp,
            analytics,
            client,
        } => start_daemon(*tcp, analytics, client).map(|m| println!("{m}")),
        DaemonAction::Run {
            tcp,
            max_jobs,
            analytics,
            client,
        } => {
            let mut endpoints = vec![client.endpoint.clone()];
            endpoints.extend(tcp.map(Endpoint::Tcp));

            let mut config = SchedulerConfig::default();

            if let Some(max_jobs) = max_jobs {
                config.max_concurrent_jobs = *max_jobs;
            }

            serve_with_analytics(&endpoints, config, analytics.sink()?)
                .map_err(|e| format!("{}: {e}", client.endpoint))
        }
        DaemonAction::Stop { client } => {
            call(client, &Request::Shutdown)?;
            println!("daemon stopped");

            Ok(())
        }
        DaemonAction::Status { client } => match ping(client) {
            Some(version) => {
                println!("daemon {version} running at {}", client.endpoint);

                Ok(())
            }
            None => Err(format!("no daemon at {}", client.endpoint)),
        },
    }
}

fn run_command(command: &Command) -> Result<(), String> {
    match command {
        Command::Daemon { action } => daemon(action),
        Command::Submit {
            dsn,
            out,
            view,
            route,
            client,
        } => submit(dsn, out.as_deref(), *view, route, client),
        Command::View {
            job,
            session,
            client,
        } => match (job, session) {
            (_, Some(session)) => show_session(client, *session, None),
            (Some(job), None) => show_job(client, *job),
            (None, None) => show_job(client, latest_job(client)?),
        },
        Command::Edit {
            dsn,
            out,
            route,
            client,
        } => edit(dsn, out.as_deref(), route, client),
        Command::Jobs { client } => {
            let Response::Jobs { jobs } = call(client, &Request::Jobs)? else {
                return Err("unexpected response to jobs".to_string());
            };

            for job in jobs {
                let unrouted = job
                    .unrouted
                    .map_or_else(|| "-".to_string(), |n| n.to_string());
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    job.id,
                    state_name(job.state),
                    job.pass,
                    unrouted,
                    job.name
                );
            }

            Ok(())
        }
        Command::Status { id, client } => {
            print_job(&job_info(client, &Request::Status { job: *id })?)
        }
        Command::Cancel { id, client } => {
            print_job(&job_info(client, &Request::Cancel { job: *id })?)
        }
        Command::Pause { id, client } => {
            print_job(&job_info(client, &Request::Pause { job: *id })?)
        }
        Command::Resume { id, client } => {
            print_job(&job_info(client, &Request::Resume { job: *id })?)
        }
        Command::Result { id, output, client } => fetch_result(client, *id, output).map(|_| ()),
        Command::Events { id, client } => {
            let mut stdout = std::io::stdout().lock();

            follow(client, *id, |line| {
                let _ = writeln!(stdout, "{line}");
            })
        }
        Command::Mcp { http, client } => {
            start_daemon(None, &AnalyticsArgs::default(), client)?;
            let endpoint = client.endpoint.clone();
            let outcome = match http {
                Some(addr) => oxitrace_mcp::run_http(endpoint, *addr),
                None => oxitrace_mcp::run_stdio(endpoint),
            };

            outcome.map_err(|e| e.to_string())
        }
        Command::Impedance(args) => impedance(args),
        Command::Api { addr, client } => {
            start_daemon(None, &AnalyticsArgs::default(), client)?;
            eprintln!("api listening on http://{addr}/api/v1");

            oxitrace_api::run(client.endpoint.clone(), *addr).map_err(|e| e.to_string())
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse_from(freerouting_flags(std::env::args()));
    let outcome = match (&cli.command, &cli.input, &cli.output) {
        (Some(command), _, _) => run_command(command),
        (None, Some(input), _) if cli.drc.is_some() => drc_once(&cli, input),
        (None, Some(input), Some(output)) => route_once(&cli, input, output),
        _ => Err("--input and --output are required".to_string()),
    };

    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("oxt: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Progress {
    started: Instant,
    stop: Arc<AtomicBool>,
    deadline: Option<Instant>,
    writer: SessionWriter,
    output: PathBuf,
    best: Mutex<i32>,
    next_candidate: Mutex<Instant>,
    ndjson: bool,
}

impl Progress {
    fn save(&self, board: &BasicBoard) {
        if let Ok(bytes) = self.writer.write(board) {
            let _ = std::fs::write(&self.output, bytes);
        }
    }
}

impl JobControl for Progress {
    fn cancel_requested(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    fn checkpoint(&self, board: &BasicBoard, phase: RoutePhase, pass: i32) {
        let phase = match phase {
            RoutePhase::Autoroute => "autoroute",
            RoutePhase::Optimize => "optimize",
            RoutePhase::Done => return,
        };
        let unrouted = incomplete_count(board);
        let seconds = self.started.elapsed().as_secs_f64();
        eprintln!("{seconds:9.3}s {phase} pass {pass}: {unrouted} unrouted");

        if self.ndjson {
            let stage = if phase == "autoroute" {
                "routing"
            } else {
                "optimization"
            };
            let line = serde_json::json!({
                "event": "board_updated",
                "stage": stage,
                "pass": pass,
                "unrouted": unrouted,
                "elapsed_seconds": (seconds * 1000.0).round() / 1000.0,
                "message": "Board updated",
            });
            println!("{line}");
        }

        *self
            .next_candidate
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now() + MIN_CANDIDATE_INTERVAL;
        let mut best = self.best.lock().unwrap_or_else(PoisonError::into_inner);

        if unrouted <= *best {
            *best = unrouted;
            self.save(board);
        }
    }

    fn candidate(&self, board: &BasicBoard) {
        let Ok(mut next) = self.next_candidate.try_lock() else {
            return;
        };
        let checked = Instant::now();

        if checked < *next {
            return;
        }

        let unrouted = incomplete_count(board);
        let mut best = self.best.lock().unwrap_or_else(PoisonError::into_inner);

        if unrouted < *best {
            *best = unrouted;
            let seconds = self.started.elapsed().as_secs_f64();
            eprintln!("{seconds:9.3}s autoroute progress: {unrouted} unrouted");
            self.save(board);
        }

        *next =
            Instant::now() + (checked.elapsed() * CANDIDATE_COST_RATIO).max(MIN_CANDIDATE_INTERVAL);
    }
}

fn interrupt_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let handler = Arc::clone(&flag);
    let installed = ctrlc::set_handler(move || {
        if handler.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }

        eprintln!("oxt: stopping, writing the best result so far");
    });

    if let Err(e) = installed {
        eprintln!("oxt: Ctrl+C handler unavailable: {e}");
    }

    flag
}

fn read_pairs(board: &BasicBoard, path: &Path) -> Result<Vec<DiffPair>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let pairs = parse_pairs_file(&text).map_err(|e| format!("{}: {e}", path.display()))?;

    for name in pairs.iter().flat_map(|p| [&p.p, &p.n]) {
        if board.rules.nets.get_by_name(name).is_empty() {
            return Err(format!("{}: unknown net {name}", path.display()));
        }
    }

    Ok(pairs)
}

fn pair_line(r: &PairResult) -> serde_json::Value {
    eprintln!(
        "pair {} {}: coupled {:.2} of {:.2} mm, skew {:+.2} -> {:+.2} mm",
        r.p, r.n, r.coupled_mm, r.length_mm, r.skew_before_mm, r.skew_after_mm,
    );

    serde_json::json!({
        "p": r.p,
        "n": r.n,
        "coupled_mm": r.coupled_mm,
        "length_mm": r.length_mm,
        "skew_before_mm": r.skew_before_mm,
        "skew_after_mm": r.skew_after_mm,
    })
}

fn si_patterns(cli: &Cli) -> Vec<String> {
    cli.si_nets
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

fn return_path_check(
    board: &mut BasicBoard,
    cli: &Cli,
) -> Result<Option<ReturnPathSummary>, String> {
    if cli.si_nets.is_none() && cli.return_vias.is_none() {
        return Ok(None);
    }

    let patterns = si_patterns(cli);
    let summary = check_return_path(
        board,
        &patterns,
        cli.return_vias.as_deref(),
        true,
        cli.return_via_distance,
    )
    .map_err(|e| format!("--return-vias: {e}"))?;

    if cli.return_vias.is_some() {
        eprintln!("return vias: placed {}", summary.placed);
    }

    eprintln!(
        "return path: {} traces over plane gaps or splits, {} layer changes over a gap or split or without a return via within {} mm, at least {} forced by pin positions",
        summary.plane_crossings.len(),
        summary.layer_changes.len(),
        cli.return_via_distance,
        summary.unavoidable.values().sum::<usize>(),
    );

    Ok(Some(summary))
}

fn tune_lengths(
    board: &mut BasicBoard,
    groups: &[TuneGroup],
    cli: &Cli,
) -> Result<Vec<serde_json::Value>, String> {
    let numbers = |list: Option<&str>| {
        list.map(parse_layer_heights)
            .transpose()
            .map(Option::unwrap_or_default)
    };
    let measure = Measure {
        layer_heights_mm: numbers(cli.layer_heights.as_deref())?,
        layer_delays_ps_per_mm: numbers(cli.layer_delays.as_deref())?,
    };
    let results = tune(board, groups, &measure);

    Ok(results
        .iter()
        .map(|r| {
            let tolerance = groups
                .iter()
                .find(|g| g.name == r.group)
                .map_or(0.0, |g| g.tolerance_mm);
            let missing = r.missing_mm(tolerance);
            let unit = r.unit;

            eprintln!(
                "tune {}: {} {:.2} -> {:.2} {unit} of {:.2}{}",
                r.group,
                r.net,
                r.before_mm,
                r.after_mm,
                r.target_mm,
                if missing > 0.0 {
                    format!(", {missing:.2} {unit} short (no room)")
                } else {
                    String::new()
                },
            );

            serde_json::json!({
                "group": r.group,
                "net": r.net,
                "unit": r.unit,
                "target_mm": r.target_mm,
                "before_mm": r.before_mm,
                "after_mm": r.after_mm,
                "missing_mm": missing,
            })
        })
        .collect())
}
