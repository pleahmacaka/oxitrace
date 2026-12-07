use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use serde_json::Value;

use super::{
    AUTOROUTE_ONLY, JOB_TIMEOUT, Options, Result, prefixed, slash_path, wait_or_kill,
    workspace_root,
};

struct Row {
    board: String,
    java_open: Option<i64>,
    rust_open: Option<i64>,
    ses_match: bool,
    java_seconds: Option<f64>,
    rust_seconds: f64,
    note: String,
}

pub(crate) fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn open_connections(manifest: &Value) -> Option<i64> {
    manifest["board_statistics"]["connections"]["incomplete_count"].as_i64()
}

pub(crate) fn collect_manifests(
    dir: &Path,
    root: &Path,
    filter: &str,
    out: &mut Vec<PathBuf>,
) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect_manifests(&path, root, filter, out)?;
        } else if path.extension().is_some_and(|e| e == "json")
            && slash_path(path.strip_prefix(root)?).contains(filter)
        {
            let relative = path.strip_prefix(root)?;
            out.push(relative.with_file_name(relative.file_stem().unwrap_or_default()));
        }
    }

    Ok(())
}

fn compare_board(root: &Path, oxt: &Path, board: &Path) -> Result<Row> {
    let name = slash_path(board);
    let oracle = |ext: &str| root.join(format!("oracle/autoroute/{name}.{ext}"));
    let out = |ext: &str| root.join(format!("target/compare/{name}.{ext}"));
    let java = read_json(&oracle("json"));
    let ses = out("ses");
    let result = out("json");
    let log = out("log");

    if let Some(parent) = ses.parent() {
        fs::create_dir_all(parent)?;
    }

    for stale in [&ses, &result] {
        if stale.exists() {
            fs::remove_file(stale)?;
        }
    }

    let started = Instant::now();
    let log_file = File::create(&log)?;
    let child = Command::new(oxt)
        .arg("-de")
        .arg(root.join(format!("vendor/freerouting/{name}.dsn")))
        .arg("-do")
        .arg(&ses)
        .arg("--deterministic")
        .args(AUTOROUTE_ONLY)
        .arg(format!("--router.job_timeout={JOB_TIMEOUT}"))
        .arg(prefixed("--router.result_json=", &result))
        .stdin(Stdio::null())
        .stdout(log_file.try_clone()?)
        .stderr(log_file)
        .spawn()?;
    let status = wait_or_kill(child)?;
    let rust_seconds = started.elapsed().as_secs_f64();
    let rust = read_json(&result);
    let java_ses = fs::read(oracle("ses")).ok();
    let note = match status {
        None => "killed".to_string(),
        Some(s) if !s.success() => fs::read_to_string(&log)?
            .lines()
            .last()
            .unwrap_or_default()
            .to_string(),
        Some(_) => String::new(),
    };

    Ok(Row {
        board: name,
        java_open: java.as_ref().and_then(open_connections),
        rust_open: rust.as_ref().and_then(open_connections),
        ses_match: java_ses.is_some() && java_ses == fs::read(&ses).ok(),
        java_seconds: java
            .as_ref()
            .and_then(|j| j["phases"]["autorouter"]["duration_seconds"].as_f64()),
        rust_seconds,
        note,
    })
}

fn show(value: Option<impl ToString>) -> String {
    value.map_or_else(|| "-".to_string(), |v| v.to_string())
}

pub fn compare(options: &Options) -> Result<()> {
    let root = workspace_root()?;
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
    let oracle_root = root.join("oracle/autoroute");
    let mut boards = Vec::new();
    collect_manifests(&oracle_root, &oracle_root, &options.filter, &mut boards)?;

    let next = AtomicUsize::new(0);
    let rows = Mutex::new(Vec::new());
    thread::scope(|s| {
        for _ in 0..options.jobs {
            s.spawn(|| {
                while let Some(board) = boards.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let row = compare_board(&root, &oxt, board).unwrap_or_else(|e| Row {
                        board: slash_path(board),
                        java_open: None,
                        rust_open: None,
                        ses_match: false,
                        java_seconds: None,
                        rust_seconds: 0.0,
                        note: e.to_string(),
                    });
                    rows.lock().expect("rows").push(row);
                }
            });
        }
    });

    let mut rows = rows.into_inner().expect("rows");
    rows.sort_by(|a, b| a.board.cmp(&b.board));

    println!("board\tjava_open\trust_open\tses\tjava_s\trust_s\tnote");

    for r in &rows {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{:.2}\t{}",
            r.board,
            show(r.java_open),
            show(r.rust_open),
            if r.ses_match { "same" } else { "diff" },
            show(r.java_seconds.map(|s| format!("{s:.2}"))),
            r.rust_seconds,
            r.note
        );
    }

    let completion = rows
        .iter()
        .filter(|r| r.java_open.is_some() && r.java_open == r.rust_open)
        .count();
    let ses = rows.iter().filter(|r| r.ses_match).count();
    let java_total: f64 = rows.iter().filter_map(|r| r.java_seconds).sum();
    let rust_total: f64 = rows.iter().map(|r| r.rust_seconds).sum();

    println!(
        "{} boards: {completion} same open count, {ses} identical SES, java {java_total:.1}s, oxt {rust_total:.1}s",
        rows.len()
    );

    Ok(())
}
