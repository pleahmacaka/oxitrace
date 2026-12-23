use std::collections::hash_map::DefaultHasher;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use oxitrace_board::facade::BasicBoard;
use oxitrace_io::{
    BoardReadResult, ParserInfo, read_board, read_rules, replace_routes_with_session,
};
use oxitrace_router::board_statistics::{BoardStatistics, Bounds};
use oxitrace_router::post_load::prepare_loaded_board;
use oxitrace_router::settings::RouterSettings;
use serde_json::{Value, json};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use super::{
    BOARD_DIRS, HEAP, JOB_TIMEOUT, KILL_AFTER, Options, Paths, Result, build_jar, java,
    java_command, slash_path,
};
use crate::compare::{collect_manifests, read_json};

const LENGTH_TOLERANCE: f64 = 0.05;
const RUST_DEFAULT_MB: f64 = 1_000.0;
const JAVA_DEFAULT_MB: f64 = 2_000.0;
const JAVA_MAX_RESERVE_MB: f64 = 4_500.0;
const CALIBRATION_BOARDS: usize = 3;
const CALIBRATION_SECONDS: (f64, f64, f64) = (15.0, 40.0, 90.0);
const CALIBRATION_LANES: [usize; 4] = [2, 3, 4, 5];
const MAX_INFLATION: f64 = 0.03;

#[derive(Clone, Copy, Default)]
pub(crate) struct Metrics {
    pub(crate) unrouted: i64,
    pub(crate) vias: i64,
    pub(crate) length_mm: f64,
    pub(crate) violations: i64,
}

#[derive(Clone, Default)]
struct Run {
    seconds: f64,
    peak_mb: f64,
    finished: bool,
    note: String,
}

struct Row {
    board: String,
    java: Option<Metrics>,
    rust: Option<Metrics>,
    loader_matches_manifest: bool,
    java_run: Option<Run>,
    rust_run: Run,
}

impl Row {
    fn failed(board: String, note: String) -> Row {
        Row {
            board,
            java: None,
            rust: None,
            loader_matches_manifest: false,
            java_run: None,
            rust_run: Run {
                note,
                ..Run::default()
            },
        }
    }

    fn failures(&self) -> Vec<&'static str> {
        let (Some(java), Some(rust)) = (self.java, self.rust) else {
            return vec!["no result"];
        };
        let mut failures = Vec::new();

        if rust.unrouted > java.unrouted {
            failures.push("unrouted");
        }

        if rust.violations > java.violations {
            failures.push("drc");
        }

        if rust.unrouted < java.unrouted {
            return failures;
        }

        if rust.vias > java.vias {
            failures.push("vias");
        }

        if rust.length_mm > java.length_mm * (1.0 + LENGTH_TOLERANCE) {
            failures.push("length");
        }

        failures
    }

    fn both_finished(&self) -> Option<(&Run, &Run)> {
        let java = self.java_run.as_ref()?;

        (java.finished && self.rust_run.finished).then_some((java, &self.rust_run))
    }
}

struct Gate {
    free_mb: Mutex<u64>,
    released: Condvar,
    budget_mb: u64,
}

impl Gate {
    fn new(budget_mb: u64) -> Gate {
        Gate {
            free_mb: Mutex::new(budget_mb),
            released: Condvar::new(),
            budget_mb,
        }
    }

    fn run<T>(&self, estimate_mb: f64, job: impl FnOnce() -> T) -> T {
        let want = (estimate_mb.ceil() as u64).clamp(1, self.budget_mb);
        let mut free = self.free_mb.lock().expect("memory gate");

        while *free < want {
            free = self.released.wait(free).expect("memory gate");
        }

        *free -= want;
        drop(free);

        let out = job();

        *self.free_mb.lock().expect("memory gate") += want;
        self.released.notify_all();

        out
    }
}

struct Context {
    root: PathBuf,
    oxt: PathBuf,
    oxt_hash: u64,
    java: Option<JavaSide>,
    lanes: usize,
    force: bool,
    gate: Gate,
}

struct JavaSide {
    paths: Paths,
    key: String,
}

impl Context {
    fn out(&self, name: &str, ext: &str) -> PathBuf {
        self.root.join(format!("target/quality/{name}.{ext}"))
    }

    fn rust_key(&self, settings: &Value) -> String {
        format!(
            "{:016x} {:016x} {JOB_TIMEOUT} lanes={}",
            self.oxt_hash,
            hash_bytes(settings.to_string().as_bytes()),
            self.lanes
        )
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);

    hasher.finish()
}

fn hash_file(path: &Path) -> Result<u64> {
    Ok(hash_bytes(&fs::read(path)?))
}

pub(crate) fn load(dsn: &Path) -> Result<(Box<BasicBoard>, ParserInfo, String)> {
    let bytes = fs::read(dsn)?;
    let BoardReadResult::Success {
        mut board,
        parser,
        design_name,
        ..
    } = read_board(&bytes, None)
    else {
        return Err(format!("{}: not loadable", dsn.display()).into());
    };

    if let Ok(rules) = fs::read(dsn.with_extension("rules")) {
        read_rules(&rules, &mut board, &parser)?;
    }

    let mut settings = RouterSettings::default();
    settings.set_layer_count(board.layer_count().max(0) as usize);
    prepare_loaded_board(&mut board, &mut settings);

    Ok((board, parser, design_name))
}

pub(crate) fn metrics(dsn: &Path, ses: &Path) -> Result<Metrics> {
    let (mut board, ..) = load(dsn)?;
    replace_routes_with_session(&mut board, &fs::read(ses)?)?;
    let stats = BoardStatistics::new(&board, Bounds::default());

    Ok(Metrics {
        unrouted: i64::from(stats.incomplete_count),
        vias: i64::from(stats.via_count),
        length_mm: f64::from(stats.trace_length_mm),
        violations: i64::from(stats.violation_count),
    })
}

fn manifest_metrics(manifest: &Value) -> Option<Metrics> {
    let stats = &manifest["board_statistics"];

    Some(Metrics {
        unrouted: stats["connections"]["incomplete_count"].as_i64()?,
        vias: stats["vias"]["total_count"].as_i64()?,
        length_mm: stats["traces"]["total_length_mm"].as_f64()?,
        violations: stats["clearance_violations"]["total_count"].as_i64()?,
    })
}

fn same_metrics(a: &Metrics, b: &Metrics) -> bool {
    a.unrouted == b.unrouted
        && a.vias == b.vias
        && a.violations == b.violations
        && (a.length_mm - b.length_mm).abs() <= 0.01 * b.length_mm.max(1.0)
}

const FINE_POLL_WINDOW: Duration = Duration::from_secs(2);
const FINE_POLL: Duration = Duration::from_millis(5);
const COARSE_POLL: Duration = Duration::from_millis(100);

pub(crate) fn run_sampled(command: &mut Command) -> Result<(f64, f64, Option<ExitStatus>)> {
    let started = Instant::now();
    let mut child = command.spawn()?;
    let pid = Pid::from_u32(child.id());
    let mut system = System::new()?;
    let mut peak = 0u64;
    let deadline = started + KILL_AFTER;

    let status = loop {
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            false,
            ProcessRefreshKind::nothing().with_memory(),
        );
        peak = peak.max(system.process(pid).map_or(0, |p| p.memory()));

        if let Some(status) = child.try_wait()? {
            break Some(status);
        }

        if Instant::now() > deadline {
            child.kill()?;
            child.wait()?;

            break None;
        }

        thread::sleep(if started.elapsed() < FINE_POLL_WINDOW {
            FINE_POLL
        } else {
            COARSE_POLL
        });
    };

    Ok((started.elapsed().as_secs_f64(), peak as f64 / 1e6, status))
}

fn outcome(status: Option<ExitStatus>, result: &Path, log: &Path) -> (bool, String) {
    let completed =
        || read_json(result).is_some_and(|r| r["final_state"].as_str() == Some("COMPLETED"));

    match status {
        None => (false, "killed".to_string()),
        Some(s) if !s.success() => (
            false,
            String::from_utf8_lossy(&fs::read(log).unwrap_or_default())
                .lines()
                .last()
                .unwrap_or_default()
                .to_string(),
        ),
        Some(_) if completed() => (true, String::new()),
        Some(_) => (false, "timed out".to_string()),
    }
}

fn run_oxt(
    oxt: &Path,
    dsn: &Path,
    ses: &Path,
    settings: &Value,
    deterministic: bool,
) -> Result<Run> {
    let enabled = |section: &str| settings[section]["enabled"].as_bool().unwrap_or(true);
    let result = ses.with_extension("rust.json");
    let log = ses.with_extension("log");

    for stale in [ses, &result] {
        if stale.exists() {
            fs::remove_file(stale)?;
        }
    }

    let mut command = Command::new(oxt);
    command
        .arg("-de")
        .arg(dsn)
        .arg("-do")
        .arg(ses)
        .arg(format!(
            "--router.optimizer.enabled={}",
            enabled("optimizer")
        ))
        .arg(format!("--router.fanout.enabled={}", enabled("fanout")))
        .arg(format!("--router.job_timeout={JOB_TIMEOUT}"))
        .arg(super::prefixed("--router.result_json=", &result))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(&log)?);

    if deterministic {
        command.arg("--deterministic");
    }

    let (seconds, peak_mb, status) = run_sampled(&mut command)?;
    let (finished, note) = outcome(status, &result, &log);

    Ok(Run {
        seconds,
        peak_mb,
        finished,
        note,
    })
}

fn run_java(side: &JavaSide, board: &Path) -> Result<Run> {
    let paths = &side.paths;
    let (ses, manifest, work) = (paths.ses(board), paths.manifest(board), paths.work(board));

    for stale in [&ses, &manifest] {
        if stale.exists() {
            fs::remove_file(stale)?;
        }
    }

    fs::create_dir_all(&work)?;

    if let Some(parent) = ses.parent() {
        fs::create_dir_all(parent)?;
    }

    let log_path = work.join("stdout.log");
    let log = File::create(&log_path)?;
    let mut command = java_command(paths, board);
    command.stdout(log.try_clone()?).stderr(log);

    let (seconds, peak_mb, status) = run_sampled(&mut command)?;
    let (finished, note) = outcome(status, &manifest, &log_path);
    let note = if status.is_some_and(|s| s.success()) && !ses.exists() {
        "rejected".to_string()
    } else {
        note
    };

    Ok(Run {
        seconds,
        peak_mb,
        finished,
        note,
    })
}

fn run_json(run: &Run) -> Value {
    json!({
        "seconds": run.seconds,
        "peak_mb": run.peak_mb,
        "finished": run.finished,
        "note": run.note,
    })
}

fn run_from_json(v: &Value) -> Option<Run> {
    Some(Run {
        seconds: v["seconds"].as_f64()?,
        peak_mb: v["peak_mb"].as_f64()?,
        finished: v["finished"].as_bool()?,
        note: v["note"].as_str()?.to_string(),
    })
}

fn cached_run(path: &Path, key: &str, output: &Path) -> Option<Run> {
    let cached = read_json(path)?;

    if cached["key"].as_str() != Some(key) || !output.exists() {
        return None;
    }

    run_from_json(&cached["run"])
}

fn store_run(path: &Path, key: &str, run: &Run) -> Result<()> {
    fs::write(
        path,
        serde_json::to_string_pretty(&json!({ "key": key, "run": run_json(run) }))?,
    )?;

    Ok(())
}

struct Estimate {
    name: String,
    java_seconds: f64,
    java_mb: f64,
    rust_seconds: f64,
    rust_mb: f64,
}

fn log_span(log: &Path) -> Option<f64> {
    let meta = fs::metadata(log).ok()?;

    Some(
        meta.modified()
            .ok()?
            .duration_since(meta.created().ok()?)
            .ok()?
            .as_secs_f64(),
    )
}

fn estimate(context: &Context, name: &str) -> Estimate {
    let previous =
        read_json(&context.out(name, "rust-run.json")).and_then(|v| run_from_json(&v["run"]));
    let legacy = read_json(&context.out(name, "result.json"));
    let rust_seconds = previous
        .as_ref()
        .map(|r| r.seconds)
        .or_else(|| legacy.as_ref().and_then(|v| v["rust_seconds"].as_f64()))
        .unwrap_or(0.0);
    let rust_peak = previous
        .as_ref()
        .map(|r| r.peak_mb)
        .or_else(|| legacy.as_ref().and_then(|v| v["rust_peak_mb"].as_f64()))
        .filter(|&mb| mb > 0.0);

    let manifest = read_json(&context.root.join(format!("oracle/{name}.json")));
    let measured_java = context.java.as_ref().and_then(|side| {
        let board = PathBuf::from(format!("{name}.dsn"));

        read_json(&side.paths.manifest(&board).with_extension("run.json"))
            .and_then(|v| run_from_json(&v["run"]))
    });
    let java_seconds = measured_java
        .as_ref()
        .map(|r| r.seconds)
        .or_else(|| {
            log_span(
                &context
                    .root
                    .join(format!("target/oracle/{name}.dsn/stdout.log")),
            )
        })
        .unwrap_or(0.0);
    let java_peak = measured_java
        .as_ref()
        .map(|r| r.peak_mb)
        .or_else(|| {
            manifest
                .as_ref()
                .and_then(|m| m["resource_usage"]["peak_memory"].as_f64())
        })
        .filter(|&mb| mb > 0.0);

    Estimate {
        name: name.to_string(),
        java_seconds,
        java_mb: java_peak.map_or(JAVA_DEFAULT_MB, |mb| {
            (mb * 1.5 + 300.0).min(JAVA_MAX_RESERVE_MB)
        }),
        rust_seconds,
        rust_mb: rust_peak.map_or(RUST_DEFAULT_MB, |mb| mb * 1.2),
    }
}

fn check_board(context: &Context, estimate: &Estimate) -> Result<Row> {
    let name = &estimate.name;
    let manifest = read_json(&context.root.join(format!("oracle/{name}.json")))
        .ok_or("manifest unreadable")?;
    let dsn = context.root.join(format!("vendor/freerouting/{name}.dsn"));
    let rust_ses = context.out(name, "ses");

    if let Some(parent) = rust_ses.parent() {
        fs::create_dir_all(parent)?;
    }

    let (java_ses, java_manifest, java_run) = match &context.java {
        Some(side) => {
            let board = PathBuf::from(format!("{name}.dsn"));
            let ses = side.paths.ses(&board);
            let result = side.paths.manifest(&board);
            let cache = result.with_extension("run.json");
            let run = match cached_run(&cache, &side.key, &result).filter(|_| !context.force) {
                Some(run) => run,
                None => {
                    let run = context
                        .gate
                        .run(estimate.java_mb, || run_java(side, &board))?;
                    store_run(&cache, &side.key, &run)?;

                    run
                }
            };

            (ses, read_json(&result), Some(run))
        }
        None => {
            let run = Run {
                seconds: java_seconds(&manifest).unwrap_or(0.0),
                peak_mb: manifest["resource_usage"]["peak_memory"]
                    .as_f64()
                    .unwrap_or(0.0),
                finished: manifest["final_state"].as_str() == Some("COMPLETED"),
                note: String::new(),
            };

            (
                context.root.join(format!("oracle/{name}.ses")),
                Some(manifest.clone()),
                Some(run),
            )
        }
    };

    let rust_key = context.rust_key(&manifest["settings_snapshot"]);
    let rust_cache = context.out(name, "rust-run.json");
    let rust_run = match cached_run(&rust_cache, &rust_key, &rust_ses).filter(|_| !context.force) {
        Some(run) => run,
        None => {
            let run = context.gate.run(estimate.rust_mb, || {
                run_oxt(
                    &context.oxt,
                    &dsn,
                    &rust_ses,
                    &manifest["settings_snapshot"],
                    false,
                )
            })?;
            store_run(&rust_cache, &rust_key, &run)?;

            run
        }
    };

    let java = metrics(&dsn, &java_ses).ok();
    let rust = metrics(&dsn, &rust_ses).ok();
    let loader_matches_manifest = match (java, java_manifest.as_ref().and_then(manifest_metrics)) {
        (Some(loaded), Some(reported)) => same_metrics(&loaded, &reported),
        _ => false,
    };

    Ok(Row {
        board: name.to_string(),
        java,
        rust,
        loader_matches_manifest,
        java_run,
        rust_run,
    })
}

fn java_seconds(manifest: &Value) -> Option<f64> {
    if let Some(wall) = manifest["wall_seconds"].as_f64() {
        return Some(wall);
    }

    let phases = manifest["phases"].as_object()?;

    Some(
        phases
            .values()
            .filter_map(|p| p["duration_seconds"].as_f64())
            .sum(),
    )
}

fn metrics_json(m: Option<Metrics>) -> Value {
    m.map_or(Value::Null, |m| {
        json!({
            "unrouted": m.unrouted,
            "vias": m.vias,
            "length_mm": m.length_mm,
            "violations": m.violations,
        })
    })
}

fn row_json(r: &Row) -> Value {
    json!({
        "board": r.board,
        "java": metrics_json(r.java),
        "rust": metrics_json(r.rust),
        "loader_matches_manifest": r.loader_matches_manifest,
        "java_run": r.java_run.as_ref().map(run_json),
        "rust_run": run_json(&r.rust_run),
        "failures": r.failures(),
    })
}

fn show(m: Option<Metrics>) -> String {
    m.map_or_else(
        || "-\t-\t-\t-".to_string(),
        |m| {
            format!(
                "{}\t{}\t{:.1}\t{}",
                m.unrouted, m.vias, m.length_mm, m.violations
            )
        },
    )
}

fn show_run(run: Option<&Run>) -> String {
    run.map_or_else(
        || "-\t-".to_string(),
        |r| format!("{:.1}\t{:.0}", r.seconds, r.peak_mb),
    )
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }

    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;

    Some(if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    })
}

fn geometric_mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty())
        .then(|| (values.iter().map(|v| v.ln()).sum::<f64>() / values.len() as f64).exp())
}

fn ratio_text(values: Vec<f64>) -> String {
    let geo = geometric_mean(&values);

    match (median(values), geo) {
        (Some(m), Some(g)) => format!("median {m:.2}x, geometric mean {g:.2}x"),
        _ => "no boards".to_string(),
    }
}

pub(crate) fn build_oxt(root: &Path) -> Result<PathBuf> {
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "-p", "oxitrace-cli"])
        .current_dir(root)
        .status()?;

    if !status.success() {
        return Err(format!("building oxt failed: {status}").into());
    }

    Ok(root
        .join("target/release")
        .join(format!("oxt{}", std::env::consts::EXE_SUFFIX)))
}

fn collect_boards(root: &Path, filter: &str) -> Result<Vec<String>> {
    let oracle_root = root.join("oracle");
    let (include, exclude) = match filter.strip_prefix('!') {
        Some(excluded) => ("", Some(excluded)),
        None => (filter, None),
    };
    let mut boards: Vec<PathBuf> = Vec::new();

    for dir in BOARD_DIRS {
        collect_manifests(&oracle_root.join(dir), &oracle_root, include, &mut boards)?;
    }

    Ok(boards
        .iter()
        .map(|b| slash_path(b))
        .filter(|b| exclude.is_none_or(|e| !b.contains(e)))
        .collect())
}

fn shard(root: &Path, boards: Vec<String>, (index, count): (usize, usize)) -> Vec<String> {
    let mut timed: Vec<(bool, f64, String)> = boards
        .into_iter()
        .map(|b| {
            let manifest = read_json(&root.join(format!("oracle/{b}.json")));
            let left_open = manifest
                .as_ref()
                .and_then(manifest_metrics)
                .is_some_and(|m| m.unrouted > 0);

            (
                left_open,
                manifest.as_ref().and_then(java_seconds).unwrap_or(0.0),
                b,
            )
        })
        .collect();
    timed.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    timed
        .into_iter()
        .skip(index - 1)
        .step_by(count)
        .map(|(_, _, b)| b)
        .collect()
}

pub fn quality(options: &Options) -> Result<()> {
    let root = super::workspace_root()?;
    let oxt = match &options.oxt {
        Some(oxt) => oxt.clone(),
        None => build_oxt(&root)?,
    };
    let boards = shard(
        &root,
        collect_boards(&root, &options.filter)?,
        options.shard,
    );

    if options.calibrate {
        return calibrate(&root, &oxt, &boards);
    }

    let java = if options.java {
        let vendor = root.join("vendor/freerouting");
        let jar = build_jar(&vendor)?;
        let key = format!(
            "{:016x} {HEAP} {JOB_TIMEOUT} lanes={}",
            hash_file(&jar)?,
            options.jobs
        );

        Some(JavaSide {
            paths: Paths {
                out: root.join("target/quality-java"),
                work: root.join("target/quality-java-work"),
                extra_args: &[],
                vendor,
                java: java(),
                jar,
            },
            key,
        })
    } else {
        None
    };

    let context = Context {
        oxt_hash: hash_file(&oxt)?,
        root,
        oxt,
        java,
        lanes: options.jobs,
        force: options.force,
        gate: Gate::new(options.mem_budget_mb),
    };

    let mut queue: Vec<Estimate> = boards.iter().map(|b| estimate(&context, b)).collect();
    queue.sort_by(|a, b| {
        let total = |e: &Estimate| {
            e.rust_seconds
                + if context.java.is_some() {
                    e.java_seconds
                } else {
                    0.0
                }
        };

        total(b)
            .total_cmp(&total(a))
            .then_with(|| a.name.cmp(&b.name))
    });

    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let rows = Mutex::new(Vec::new());

    thread::scope(|s| {
        for _ in 0..context.lanes {
            s.spawn(|| {
                while let Some(estimate) = queue.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let row = check_board(&context, estimate)
                        .unwrap_or_else(|e| Row::failed(estimate.name.clone(), e.to_string()));
                    println!(
                        "[{}/{}] java {} rust {:.1}s {} {}",
                        done.fetch_add(1, Ordering::Relaxed) + 1,
                        queue.len(),
                        row.java_run
                            .as_ref()
                            .map_or_else(|| "-".to_string(), |r| format!("{:.1}s", r.seconds)),
                        row.rust_run.seconds,
                        row.failures().join(","),
                        row.board
                    );
                    rows.lock().expect("rows").push(row);
                }
            });
        }
    });

    let mut rows = rows.into_inner().expect("rows");
    rows.sort_by(|a, b| a.board.cmp(&b.board));

    report(&context, &rows)
}

fn report(context: &Context, rows: &[Row]) -> Result<()> {
    let mut table = String::from(
        "board\tjava_unrouted\tjava_vias\tjava_mm\tjava_drc\trust_unrouted\trust_vias\trust_mm\trust_drc\tjava_s\tjava_mb\trust_s\trust_mb\tfails\tnote\n",
    );

    for r in rows {
        let notes: Vec<&str> = [
            r.java_run
                .as_ref()
                .map(|j| j.note.as_str())
                .unwrap_or_default(),
            r.rust_run.note.as_str(),
        ]
        .into_iter()
        .filter(|n| !n.is_empty())
        .collect();

        table += &format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            r.board,
            show(r.java),
            show(r.rust),
            show_run(r.java_run.as_ref()),
            show_run(Some(&r.rust_run)),
            r.failures().join(","),
            notes.join("; ")
        );
    }

    let finished: Vec<(&Run, &Run)> = rows.iter().filter_map(Row::both_finished).collect();
    let time_ratios: Vec<f64> = finished
        .iter()
        .filter(|(j, _)| j.seconds > 0.0)
        .map(|(j, r)| r.seconds / j.seconds)
        .collect();
    let memory_ratios: Vec<f64> = rows
        .iter()
        .filter_map(|r| {
            let java = r.java_run.as_ref()?;

            (java.peak_mb > 0.0 && r.rust_run.peak_mb > 0.0)
                .then(|| r.rust_run.peak_mb / java.peak_mb)
        })
        .collect();
    let java_total: f64 = rows
        .iter()
        .filter_map(|r| r.java_run.as_ref().map(|j| j.seconds))
        .sum();
    let rust_total: f64 = rows.iter().map(|r| r.rust_run.seconds).sum();
    let passing = rows.iter().filter(|r| r.failures().is_empty()).count();
    let loader = rows.iter().filter(|r| r.loader_matches_manifest).count();
    let out = context.root.join("target/quality");
    let inflation = read_json(&out.join("calibration.json"))
        .and_then(|c| c["inflation"][context.lanes.to_string()].as_f64());
    let java_source = if context.java.is_some() {
        "measured java"
    } else {
        "oracle java"
    };

    let summary = json!({
        "boards": rows.len(),
        "passing": passing,
        "loader_matches_manifest": loader,
        "java_source": java_source,
        "lanes": context.lanes,
        "lane_inflation": inflation,
        "java_seconds_total": java_total,
        "rust_seconds_total": rust_total,
        "both_finished": finished.len(),
        "time_ratio_median": median(time_ratios.clone()),
        "time_ratio_geometric_mean": geometric_mean(&time_ratios),
        "memory_ratio_median": median(memory_ratios.clone()),
    });
    let report = json!({
        "summary": summary,
        "boards": rows.iter().map(row_json).collect::<Vec<_>>(),
    });

    fs::create_dir_all(&out)?;
    fs::write(out.join("quality.tsv"), &table)?;
    fs::write(
        out.join("quality.json"),
        serde_json::to_string_pretty(&report)?,
    )?;

    for r in rows.iter().filter(|r| !r.failures().is_empty()) {
        println!("fail {}: {}", r.board, r.failures().join(","));
    }

    println!(
        "{} boards: {passing} pass, SES loader matches Java statistics on {loader} ({java_source})",
        rows.len()
    );
    println!("time java {java_total:.1}s, rust {rust_total:.1}s");
    println!(
        "rust/java time over {} boards both finish: {}",
        finished.len(),
        ratio_text(time_ratios)
    );
    println!("rust/java peak memory: {}", ratio_text(memory_ratios));
    println!(
        "{} lanes, calibrated inflation {}, report in {}",
        context.lanes,
        inflation.map_or_else(
            || "unknown (run --calibrate)".to_string(),
            |i| format!("{:.1}%", i * 100.0)
        ),
        out.display()
    );

    Ok(())
}

fn calibrate(root: &Path, oxt: &Path, boards: &[String]) -> Result<()> {
    let (low, target, high) = CALIBRATION_SECONDS;
    let previous_seconds = |name: &str| {
        let cache = root.join(format!("target/quality/{name}.rust-run.json"));
        let legacy = root.join(format!("target/quality/{name}.result.json"));

        read_json(&cache)
            .and_then(|v| v["run"]["seconds"].as_f64())
            .or_else(|| read_json(&legacy).and_then(|v| v["rust_seconds"].as_f64()))
    };
    let mut candidates: Vec<(f64, &String)> = boards
        .iter()
        .filter_map(|b| previous_seconds(b).map(|s| (s, b)))
        .filter(|(s, _)| (low..=high).contains(s))
        .collect();
    candidates.sort_by(|a, b| (a.0 - target).abs().total_cmp(&(b.0 - target).abs()));
    candidates.truncate(CALIBRATION_BOARDS);

    if candidates.is_empty() {
        return Err(format!(
            "no board with a previous Rust time between {low}s and {high}s; run quality once first"
        )
        .into());
    }

    let work = root.join("target/quality/calibrate");
    fs::create_dir_all(&work)?;
    let mut inflation = serde_json::Map::new();
    let mut per_lanes: Vec<(usize, f64)> = Vec::new();
    let mut solo = Vec::new();

    for (_, name) in &candidates {
        let manifest =
            read_json(&root.join(format!("oracle/{name}.json"))).ok_or("manifest unreadable")?;
        let dsn = root.join(format!("vendor/freerouting/{name}.dsn"));
        let run = run_oxt(
            oxt,
            &dsn,
            &work.join("solo.ses"),
            &manifest["settings_snapshot"],
            true,
        )?;
        println!("solo {:.1}s {name}", run.seconds);
        solo.push((name, dsn, manifest, run.seconds));
    }

    for lanes in CALIBRATION_LANES {
        let mut ratios = Vec::new();

        for (name, dsn, manifest, solo_seconds) in &solo {
            let times: Vec<f64> = thread::scope(|s| {
                let handles: Vec<_> = (0..lanes)
                    .map(|i| {
                        let ses = work.join(format!("lane{i}.ses"));

                        s.spawn(move || {
                            run_oxt(oxt, dsn, &ses, &manifest["settings_snapshot"], true)
                                .map(|r| r.seconds)
                                .unwrap_or(f64::NAN)
                        })
                    })
                    .collect();

                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or(f64::NAN))
                    .collect()
            });
            let mean = times.iter().sum::<f64>() / times.len() as f64;
            println!("{lanes} lanes {mean:.1}s {name}");
            ratios.push(mean / solo_seconds - 1.0);
        }

        let average = ratios.iter().sum::<f64>() / ratios.len() as f64;
        inflation.insert(lanes.to_string(), json!(average));
        per_lanes.push((lanes, average));
    }

    inflation.insert("1".to_string(), json!(0.0));
    let suggested = per_lanes
        .iter()
        .filter(|(_, i)| *i < MAX_INFLATION)
        .map(|(n, _)| *n)
        .max()
        .unwrap_or(1);

    for (lanes, i) in &per_lanes {
        println!("{lanes} lanes: {:+.1}% wall time", i * 100.0);
    }

    println!(
        "suggested --lanes {suggested} (largest under {:.0}%)",
        MAX_INFLATION * 100.0
    );
    fs::write(
        root.join("target/quality/calibration.json"),
        serde_json::to_string_pretty(&json!({
            "boards": candidates.iter().map(|(_, b)| b).collect::<Vec<_>>(),
            "inflation": inflation,
            "suggested_lanes": suggested,
        }))?,
    )?;

    Ok(())
}
