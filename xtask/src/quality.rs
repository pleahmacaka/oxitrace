use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use oxitrace_io::{BoardReadResult, read_board, replace_routes_with_session};
use oxitrace_router::board_statistics::{BoardStatistics, Bounds};
use oxitrace_router::post_load::prepare_loaded_board;
use oxitrace_router::settings::RouterSettings;
use serde_json::{Value, json};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use super::{BOARD_DIRS, JOB_TIMEOUT, KILL_AFTER, Options, Result, slash_path};
use crate::compare::{collect_manifests, read_json};

const LENGTH_TOLERANCE: f64 = 0.05;

#[derive(Clone, Copy, Default)]
struct Metrics {
    unrouted: i64,
    vias: i64,
    length_mm: f64,
    violations: i64,
}

struct Row {
    board: String,
    java: Option<Metrics>,
    rust: Option<Metrics>,
    loader_matches_manifest: bool,
    rust_seconds: f64,
    rust_peak_mb: f64,
    java_seconds: Option<f64>,
    java_peak_mb: Option<f64>,
    note: String,
}

impl Row {
    fn failures(&self) -> Vec<&'static str> {
        let (Some(java), Some(rust)) = (self.java, self.rust) else {
            return vec!["no result"];
        };
        let mut failures = Vec::new();

        if rust.unrouted > java.unrouted {
            failures.push("unrouted");
        }

        if rust.vias > java.vias {
            failures.push("vias");
        }

        if rust.violations > java.violations {
            failures.push("drc");
        }

        if rust.length_mm > java.length_mm * (1.0 + LENGTH_TOLERANCE) {
            failures.push("length");
        }

        failures
    }
}

fn metrics(dsn: &Path, ses: &Path) -> Result<Metrics> {
    let bytes = fs::read(dsn)?;
    let BoardReadResult::Success { mut board, .. } = read_board(&bytes, None) else {
        return Err(format!("{}: not loadable", dsn.display()).into());
    };
    let mut settings = RouterSettings::default();
    settings.set_layer_count(board.layer_count().max(0) as usize);
    prepare_loaded_board(&mut board, &mut settings);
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

fn run_oxt(
    oxt: &Path,
    dsn: &Path,
    ses: &Path,
    settings: &Value,
    log: &Path,
) -> Result<(f64, f64, String)> {
    let enabled = |section: &str| settings[section]["enabled"].as_bool().unwrap_or(true);
    let started = Instant::now();
    let mut child = Command::new(oxt)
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
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(log)?)
        .spawn()?;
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

        thread::sleep(Duration::from_millis(100));
    };
    let note = match status {
        None => "killed".to_string(),
        Some(s) if !s.success() => fs::read_to_string(log)?
            .lines()
            .last()
            .unwrap_or_default()
            .to_string(),
        Some(_) => String::new(),
    };

    Ok((started.elapsed().as_secs_f64(), peak as f64 / 1e6, note))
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

fn check_board(root: &Path, oxt: &Path, board: &Path, force: bool) -> Result<Row> {
    let name = slash_path(board);
    let cached = root.join(format!("target/quality/{name}.result.json"));

    let previous = read_json(&cached)
        .and_then(|v| row_from_json(&v))
        .filter(|_| !force);
    let row = route_and_measure(root, oxt, &name, previous)?;
    fs::write(&cached, serde_json::to_string_pretty(&row_json(&row))?)?;

    Ok(row)
}

fn route_and_measure(root: &Path, oxt: &Path, name: &str, previous: Option<Row>) -> Result<Row> {
    let manifest =
        read_json(&root.join(format!("oracle/{name}.json"))).ok_or("manifest unreadable")?;
    let dsn = root.join(format!("vendor/freerouting/{name}.dsn"));
    let java_ses = root.join(format!("oracle/{name}.ses"));
    let out = |ext: &str| root.join(format!("target/quality/{name}.{ext}"));
    let rust_ses = out("ses");

    if let Some(parent) = rust_ses.parent() {
        fs::create_dir_all(parent)?;
    }

    let (rust_seconds, rust_peak_mb, note) = match previous {
        Some(p) => (p.rust_seconds, p.rust_peak_mb, p.note),
        None => {
            if rust_ses.exists() {
                fs::remove_file(&rust_ses)?;
            }

            run_oxt(
                oxt,
                &dsn,
                &rust_ses,
                &manifest["settings_snapshot"],
                &out("log"),
            )?
        }
    };
    let java = metrics(&dsn, &java_ses).ok();
    let rust = if rust_ses.exists() {
        metrics(&dsn, &rust_ses).ok()
    } else {
        None
    };
    let loader_matches_manifest = match (java, manifest_metrics(&manifest)) {
        (Some(loaded), Some(reported)) => same_metrics(&loaded, &reported),
        _ => false,
    };

    Ok(Row {
        board: name.to_string(),
        java,
        rust,
        loader_matches_manifest,
        rust_seconds,
        rust_peak_mb,
        java_seconds: java_seconds(&manifest),
        java_peak_mb: manifest["resource_usage"]["peak_memory"].as_f64(),
        note,
    })
}

fn metrics_from_json(v: &Value) -> Option<Metrics> {
    Some(Metrics {
        unrouted: v["unrouted"].as_i64()?,
        vias: v["vias"].as_i64()?,
        length_mm: v["length_mm"].as_f64()?,
        violations: v["violations"].as_i64()?,
    })
}

fn row_json(r: &Row) -> Value {
    json!({
        "board": r.board,
        "java": metrics_json(r.java),
        "rust": metrics_json(r.rust),
        "loader_matches_manifest": r.loader_matches_manifest,
        "java_seconds": r.java_seconds,
        "java_peak_mb": r.java_peak_mb,
        "rust_seconds": r.rust_seconds,
        "rust_peak_mb": r.rust_peak_mb,
        "failures": r.failures(),
        "note": r.note,
    })
}

fn row_from_json(v: &Value) -> Option<Row> {
    Some(Row {
        board: v["board"].as_str()?.to_string(),
        java: metrics_from_json(&v["java"]),
        rust: metrics_from_json(&v["rust"]),
        loader_matches_manifest: v["loader_matches_manifest"].as_bool()?,
        rust_seconds: v["rust_seconds"].as_f64()?,
        rust_peak_mb: v["rust_peak_mb"].as_f64()?,
        java_seconds: v["java_seconds"].as_f64(),
        java_peak_mb: v["java_peak_mb"].as_f64(),
        note: v["note"].as_str()?.to_string(),
    })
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

pub fn quality(options: &Options) -> Result<()> {
    let root = super::workspace_root()?;
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "-p", "oxitrace-cli"])
        .current_dir(&root)
        .status()?;

    if !status.success() {
        return Err(format!("building oxt failed: {status}").into());
    }

    let oxt = root
        .join("target/release")
        .join(format!("oxt{}", std::env::consts::EXE_SUFFIX));
    let oracle_root = root.join("oracle");
    let mut boards: Vec<PathBuf> = Vec::new();

    for dir in BOARD_DIRS {
        collect_manifests(
            &oracle_root.join(dir),
            &oracle_root,
            &options.filter,
            &mut boards,
        )?;
    }

    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let rows = Mutex::new(Vec::new());

    thread::scope(|s| {
        for _ in 0..options.jobs {
            s.spawn(|| {
                while let Some(board) = boards.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let row =
                        check_board(&root, &oxt, board, options.force).unwrap_or_else(|e| Row {
                            board: slash_path(board),
                            java: None,
                            rust: None,
                            loader_matches_manifest: false,
                            rust_seconds: 0.0,
                            rust_peak_mb: 0.0,
                            java_seconds: None,
                            java_peak_mb: None,
                            note: e.to_string(),
                        });
                    println!(
                        "[{}/{}] {:.1}s {} {}",
                        done.fetch_add(1, Ordering::Relaxed) + 1,
                        boards.len(),
                        row.rust_seconds,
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

    let mut table = String::from(
        "board\tjava_unrouted\tjava_vias\tjava_mm\tjava_drc\trust_unrouted\trust_vias\trust_mm\trust_drc\tjava_s\trust_s\trust_mb\tfails\tnote\n",
    );

    for r in &rows {
        table += &format!(
            "{}\t{}\t{}\t{}\t{:.1}\t{:.0}\t{}\t{}\n",
            r.board,
            show(r.java),
            show(r.rust),
            r.java_seconds
                .map_or_else(|| "-".to_string(), |s| format!("{s:.1}")),
            r.rust_seconds,
            r.rust_peak_mb,
            r.failures().join(","),
            r.note
        );
    }

    let report: Vec<Value> = rows.iter().map(row_json).collect();
    let out = root.join("target/quality");
    fs::create_dir_all(&out)?;
    fs::write(out.join("quality.tsv"), &table)?;
    fs::write(
        out.join("quality.json"),
        serde_json::to_string_pretty(&report)?,
    )?;

    let passing = rows.iter().filter(|r| r.failures().is_empty()).count();
    let loader = rows.iter().filter(|r| r.loader_matches_manifest).count();
    let java_total: f64 = rows.iter().filter_map(|r| r.java_seconds).sum();
    let rust_total: f64 = rows.iter().map(|r| r.rust_seconds).sum();

    for r in rows.iter().filter(|r| !r.failures().is_empty()) {
        println!("fail {}: {} {}", r.board, r.failures().join(","), r.note);
    }

    println!(
        "{} boards: {passing} pass, SES loader matches Java statistics on {loader}, java {java_total:.1}s, oxt {rust_total:.1}s, report in {}",
        rows.len(),
        out.display()
    );

    Ok(())
}
