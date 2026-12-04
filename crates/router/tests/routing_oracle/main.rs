use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use oxitrace_board::facade::BasicBoard;
use oxitrace_io::{AutorouteSettings, BoardReadResult, read_board, write_ses};
use oxitrace_router::net_incompletes::incomplete_count;
use oxitrace_router::pipeline::route_board;
use oxitrace_router::post_load::prepare_loaded_board;
use oxitrace_router::settings::RouterSettings;
use serde_json::Value;

const MAX_JAVA_SECONDS: f64 = 5.0;

const QUICK_JAVA_SECONDS: f64 = 0.1;

const FULL_SET_VARIABLE: &str = "ROUTING_ORACLE_ALL";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[derive(Clone, Copy)]
struct Mode {
    oracles: &'static [&'static str],
    board_root: &'static str,
    optimizer: bool,
    fanout: bool,
}

const AUTOROUTE: Mode = Mode {
    oracles: &["oracle/autoroute"],
    board_root: "oracle/autoroute",
    optimizer: false,
    fanout: false,
};

const OPTIMIZER: Mode = Mode {
    oracles: &["oracle/optimizer"],
    board_root: "oracle/optimizer",
    optimizer: true,
    fanout: false,
};

const FULL: Mode = Mode {
    oracles: &["oracle/fixtures", "oracle/examples"],
    board_root: "oracle",
    optimizer: true,
    fanout: true,
};

struct Case {
    mode: Mode,
    manifest: PathBuf,
    board: String,
    java_seconds: f64,
    java_incomplete: i64,
    optimizer: bool,
    fanout: bool,
}

fn collect_cases(mode: Mode, dir: &Path, root: &Path, limit: f64, out: &mut Vec<Case>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("readable oracle directory")
        .map(|e| e.expect("directory entry").path())
        .collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect_cases(mode, &path, root, limit, out);
            continue;
        }

        if path.extension().is_none_or(|e| e != "json") || !path.with_extension("ses").exists() {
            continue;
        }

        let manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("readable manifest"))
                .expect("manifest json");
        let phase_seconds = |phase: &str| {
            manifest["phases"][phase]["duration_seconds"]
                .as_f64()
                .unwrap_or(0.0)
        };
        let autoroute_seconds = manifest["phases"]["autorouter"]["duration_seconds"]
            .as_f64()
            .unwrap_or(f64::INFINITY);
        let java_seconds = phase_seconds("fanout") + autoroute_seconds + phase_seconds("optimizer");
        let budgeted_seconds = if mode.fanout {
            java_seconds
        } else {
            autoroute_seconds
        };

        if manifest["final_state"] != "COMPLETED" || budgeted_seconds > limit {
            continue;
        }

        let enabled = |section: &str, default: bool| {
            manifest["settings_snapshot"][section]["enabled"]
                .as_bool()
                .unwrap_or(default)
        };
        let relative = path.strip_prefix(root).expect("manifest below root");

        out.push(Case {
            mode,
            manifest: path.clone(),
            board: relative
                .with_extension("")
                .to_string_lossy()
                .replace('\\', "/"),
            java_seconds,
            java_incomplete: manifest["board_statistics"]["connections"]["incomplete_count"]
                .as_i64()
                .unwrap_or(-1),
            optimizer: enabled("optimizer", mode.optimizer),
            fanout: enabled("fanout", mode.fanout),
        });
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

struct Outcome {
    board: String,
    ses_match: bool,
    java_incomplete: i64,
    rust_incomplete: i64,
    java_seconds: f64,
    rust_seconds: f64,
    error: Option<String>,
}

fn route_case(case: &Case) -> Result<(bool, i64), String> {
    let dsn_path = workspace_root()
        .join("vendor/freerouting")
        .join(format!("{}.dsn", case.board));
    let bytes = std::fs::read(&dsn_path).map_err(|e| format!("{}: {e}", dsn_path.display()))?;
    let file_name = dsn_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let design_name = file_name
        .rsplit_once('.')
        .map_or(file_name.as_str(), |(stem, _)| stem)
        .to_string();
    let BoardReadResult::Success {
        board,
        parser,
        autoroute_settings,
        ..
    } = read_board(&bytes, Some(&file_name))
    else {
        return Err("board did not load".to_string());
    };
    let mut board: BasicBoard = *board;
    let mut settings = RouterSettings::default();
    settings.set_layer_count(board.layer_count().max(0) as usize);

    if let Some(dsn) = &autoroute_settings {
        apply_dsn_settings(&mut settings, dsn);
    }

    settings.deterministic = true;
    settings.optimizer_enabled = case.optimizer;
    settings.fanout_enabled = case.fanout;
    prepare_loaded_board(&mut board, &mut settings);
    route_board(&mut board, &settings);

    let ses = write_ses(&board, &parser, &design_name).map_err(|e| e.to_string())?;
    let expected = std::fs::read(case.manifest.with_extension("ses")).map_err(|e| e.to_string())?;

    if ses != expected {
        let dump = workspace_root()
            .join("target/routing-oracle-actual")
            .join(
                case.mode
                    .board_root
                    .trim_start_matches("oracle")
                    .trim_start_matches('/'),
            )
            .join(format!("{}.ses", case.board));
        std::fs::create_dir_all(dump.parent().expect("dump parent")).expect("dump directory");
        std::fs::write(&dump, &ses).expect("dump written");
    }

    Ok((ses == expected, i64::from(incomplete_count(&board))))
}

fn check_case(case: &Case) -> Outcome {
    let started = Instant::now();
    let result = std::panic::catch_unwind(|| route_case(case)).unwrap_or_else(|e| {
        Err(e
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "panic".to_string()))
    });
    let (ses_match, rust_incomplete, error) = match result {
        Ok((ses_match, incomplete)) => (ses_match, incomplete, None),
        Err(e) => (false, -1, Some(e)),
    };

    Outcome {
        board: case.board.clone(),
        ses_match,
        java_incomplete: case.java_incomplete,
        rust_incomplete,
        java_seconds: case.java_seconds,
        rust_seconds: started.elapsed().as_secs_f64(),
        error,
    }
}

#[test]
fn routing_matches_java_oracle() {
    check_mode(AUTOROUTE);
}

#[test]
fn optimizer_matches_java_oracle() {
    check_mode(OPTIMIZER);
}

#[test]
fn full_pipeline_matches_java_oracle() {
    check_mode(FULL);
}

fn check_mode(mode: Mode) {
    let full_set = std::env::var_os(FULL_SET_VARIABLE).is_some();
    let limit = if full_set {
        MAX_JAVA_SECONDS
    } else {
        QUICK_JAVA_SECONDS
    };
    let mut cases = Vec::new();

    for oracle in mode.oracles {
        let root = workspace_root().join(oracle);
        collect_cases(
            mode,
            &root,
            &workspace_root().join(mode.board_root),
            limit,
            &mut cases,
        );
    }

    assert!(!cases.is_empty(), "no routed boards in {:?}", mode.oracles);

    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());

    std::thread::scope(|s| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(256 * 1024 * 1024)
                .spawn_scoped(s, || {
                    while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let outcome = check_case(case);
                        outcomes.lock().expect("outcomes").push(outcome);
                    }
                })
                .expect("worker thread");
        }
    });

    let mut outcomes = outcomes.into_inner().expect("outcomes");
    outcomes.sort_by(|a, b| a.board.cmp(&b.board));

    let mut report = String::new();
    let ses_matches = outcomes.iter().filter(|o| o.ses_match).count();
    let completion_mismatches: Vec<&Outcome> = outcomes
        .iter()
        .filter(|o| o.rust_incomplete != o.java_incomplete)
        .collect();
    let java_total: f64 = outcomes.iter().map(|o| o.java_seconds).sum();
    let rust_total: f64 = outcomes.iter().map(|o| o.rust_seconds).sum();

    for o in &outcomes {
        let ses = if o.ses_match { "ses ok" } else { "ses diff" };
        let completion = if o.rust_incomplete == o.java_incomplete {
            "open ok"
        } else {
            "open diff"
        };
        report.push_str(&format!(
            "{}: {ses}, {completion} (java {} rust {}), java {:.2}s rust {:.2}s{}\n",
            o.board,
            o.java_incomplete,
            o.rust_incomplete,
            o.java_seconds,
            o.rust_seconds,
            o.error
                .as_ref()
                .map(|e| format!(", error: {e}"))
                .unwrap_or_default()
        ));
    }

    report.push_str(&format!(
        "{} boards: {ses_matches} SES byte matches, {} completion matches, java {java_total:.1}s, rust {rust_total:.1}s\n",
        outcomes.len(),
        outcomes.len() - completion_mismatches.len()
    ));

    if !full_set {
        report.push_str(&format!(
            "quick subset (java <= {QUICK_JAVA_SECONDS}s); set {FULL_SET_VARIABLE}=1 for every board up to {MAX_JAVA_SECONDS}s\n"
        ));
    }

    println!("{report}");

    assert!(
        completion_mismatches.is_empty(),
        "unrouted connection counts differ from the Java oracle:\n{report}"
    );
}
