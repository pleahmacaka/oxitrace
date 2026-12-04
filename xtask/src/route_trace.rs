use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use super::{AUTOROUTE_ONLY, HEAP, OPTIMIZER_ONLY, Result, build_jar, java, workspace_root};

const FANOUT_ONLY: &[&str] = &[
    "--router.optimizer.enabled=false",
    "--router.fanout.enabled=true",
];
const FULL: &[&str] = &[
    "--router.optimizer.enabled=true",
    "--router.fanout.enabled=true",
];

const CONTEXT: usize = 6;

fn read_lines(path: &Path) -> Result<Vec<String>> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;

    Ok(text.lines().map(str::to_string).collect())
}

fn run(command: &mut Command, what: &str) -> Result<()> {
    let status = command.stdin(Stdio::null()).status()?;

    if !status.success() {
        return Err(format!("{what} failed: {status}").into());
    }

    Ok(())
}

fn attempt_count(lines: &[String]) -> usize {
    lines
        .iter()
        .filter(|l| l.contains("\"e\":\"attempt\""))
        .count()
}

fn show(label: &str, lines: &[String], from: usize, to: usize) {
    println!("{label}:");

    for (i, line) in lines.iter().enumerate().take(to).skip(from) {
        println!("  {i:>7} {line}");
    }
}

pub fn route_trace(board: &str, mode: &str) -> Result<()> {
    let flags = match mode {
        "autoroute" => AUTOROUTE_ONLY,
        "optimizer" => OPTIMIZER_ONLY,
        "fanout" => FANOUT_ONLY,
        "full" => FULL,
        _ => return Err(format!("unknown route-trace mode {mode}").into()),
    };
    let root = workspace_root()?;
    let vendor = root.join("vendor/freerouting");
    let dsn = vendor.join(board);

    if !dsn.exists() {
        return Err(format!("{}: no such board", dsn.display()).into());
    }

    let out = root
        .join("target/route-trace")
        .join(Path::new(board).with_extension(""));
    fs::create_dir_all(&out)?;
    let java_trace = out.join("java.jsonl");
    let rust_trace = out.join("rust.jsonl");

    run(
        Command::new(env!("CARGO"))
            .args(["build", "--release", "-p", "oxitrace-cli"])
            .current_dir(&root),
        "building oxt",
    )?;
    run(
        Command::new(
            root.join("target/release")
                .join(format!("oxt{}", std::env::consts::EXE_SUFFIX)),
        )
        .arg("-de")
        .arg(&dsn)
        .arg("-do")
        .arg(out.join("rust.ses"))
        .args(flags)
        .arg("--deterministic")
        .arg("--trace-events")
        .arg(&rust_trace),
        "oxt",
    )?;
    run(
        Command::new(java())
            .arg(HEAP)
            .arg("-Dfreerouting.logging.console.level=ERROR")
            .arg("-cp")
            .arg(build_jar(&vendor)?)
            .arg(root.join("xtask/java/RouteTraceOracle.java"))
            .arg(&dsn)
            .arg(&java_trace)
            .arg(mode)
            .current_dir(&vendor),
        "RouteTraceOracle",
    )?;

    let java_lines = read_lines(&java_trace)?;
    let rust_lines = read_lines(&rust_trace)?;
    println!(
        "java: {} events, {} attempts; rust: {} events, {} attempts",
        java_lines.len(),
        attempt_count(&java_lines),
        rust_lines.len(),
        attempt_count(&rust_lines)
    );

    let Some(first) = (0..java_lines.len().max(rust_lines.len()))
        .find(|&i| java_lines.get(i) != rust_lines.get(i))
    else {
        println!("traces identical");

        return Ok(());
    };

    let attempt = attempt_count(&java_lines[..first.min(java_lines.len())]);
    println!("first divergence at event {first}, inside attempt {attempt}");
    let from = first.saturating_sub(CONTEXT);
    show("java", &java_lines, from, first + CONTEXT);
    show("rust", &rust_lines, from, first + CONTEXT);

    Ok(())
}
