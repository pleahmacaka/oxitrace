use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

mod bench;
mod compare;
mod package_kicad;
mod quality;
mod route_trace;
mod tscircuit;

use bench::bench;
use compare::compare;
use package_kicad::package_kicad;
use quality::quality;
use route_trace::route_trace;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const USAGE: &str =
    "usage: cargo xtask oracle [--force] [--mode full|autoroute|optimizer] [--jobs N] [path-filter]
       cargo xtask geometry-oracle [CASES SEED OUT-DIR]
       cargo xtask board-oracle
       cargo xtask ses-oracle
       cargo xtask compare [--jobs N] [path-filter]
       cargo xtask quality [--java] [--calibrate] [--force] [--lanes N] [--mem-budget MB] [--shard I/N] [--oxt PATH] [path-filter|!path-filter]
       cargo xtask bench [--runs N] --fastroute PATH [path-filter]
       cargo xtask route-trace [--optimizer|--fanout|--full] BOARD
       cargo xtask package-kicad-plugin";
const BOARD_DIRS: [&str; 2] = ["fixtures", "examples"];
const JOB_TIMEOUT: &str = "00:30:00";
const KILL_AFTER: Duration = Duration::from_secs(40 * 60);
const HEAP: &str = "-Xmx4g";
const DEFAULT_JOBS: usize = 6;
const MAX_LANES: usize = 7;
const DEFAULT_MEM_BUDGET_MB: u64 = 12_000;
const AUTOROUTE_ONLY: &[&str] = &[
    "--router.optimizer.enabled=false",
    "--router.fanout.enabled=false",
];
const OPTIMIZER_ONLY: &[&str] = &[
    "--router.optimizer.enabled=true",
    "--router.fanout.enabled=false",
];
const OPTIMIZER_MAX_AUTOROUTE_SECONDS: f64 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Full,
    Autoroute,
    Optimizer,
}

struct Options {
    force: bool,
    mode: Mode,
    jobs: usize,
    filter: String,
    java: bool,
    calibrate: bool,
    mem_budget_mb: u64,
    shard: (usize, usize),
    oxt: Option<PathBuf>,
}

struct Paths {
    out: PathBuf,
    work: PathBuf,
    extra_args: &'static [&'static str],
    vendor: PathBuf,
    java: PathBuf,
    jar: PathBuf,
}

impl Paths {
    fn ses(&self, board: &Path) -> PathBuf {
        self.out.join(board.with_extension("ses"))
    }

    fn manifest(&self, board: &Path) -> PathBuf {
        self.out.join(board.with_extension("json"))
    }

    fn rejected(&self, board: &Path) -> PathBuf {
        self.out.join(board.with_extension("rejected"))
    }

    fn work(&self, board: &Path) -> PathBuf {
        self.work.join(board)
    }

    fn has_outcome(&self, board: &Path) -> bool {
        let routed = self.ses(board).exists() && self.manifest(board).exists();

        routed || self.rejected(board).exists()
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let result = match args.split_first() {
        Some((command, rest)) if command == "oracle" => {
            parse_options(rest).and_then(|o| oracle(&o))
        }
        Some((command, rest)) if command == "geometry-oracle" => geometry_oracle(rest),
        Some((command, [])) if command == "board-oracle" => {
            board_load_oracle("BoardOracle.java", "target/board-oracle")
        }
        Some((command, [])) if command == "ses-oracle" => {
            board_load_oracle("SesOracle.java", "target/ses-oracle")
        }
        Some((command, rest)) if command == "compare" => {
            parse_options(rest).and_then(|o| compare(&o))
        }
        Some((command, rest)) if command == "bench" => bench(rest),
        Some((command, rest)) if command == "quality" => {
            parse_options(rest).and_then(|o| quality(&o))
        }
        Some((command, [board])) if command == "route-trace" => route_trace(board, "autoroute"),
        Some((command, [flag, board])) if command == "route-trace" && flag.starts_with("--") => {
            route_trace(board, &flag[2..])
        }
        Some((command, [])) if command == "package-kicad-plugin" => {
            workspace_root().and_then(|root| package_kicad(&root))
        }
        _ => Err(USAGE.into()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn parse_options(args: &[String]) -> Result<Options> {
    let mut options = Options {
        force: false,
        mode: Mode::Full,
        jobs: DEFAULT_JOBS,
        filter: String::new(),
        java: false,
        calibrate: false,
        mem_budget_mb: DEFAULT_MEM_BUDGET_MB,
        shard: (1, 1),
        oxt: None,
    };

    let mut args = args.iter();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--force" => options.force = true,
            "--autoroute-only" => options.mode = Mode::Autoroute,
            "--mode" => {
                options.mode = match args.next().map(String::as_str) {
                    Some("full") => Mode::Full,
                    Some("autoroute") => Mode::Autoroute,
                    Some("optimizer") => Mode::Optimizer,
                    _ => return Err(USAGE.into()),
                };
            }
            "--jobs" => {
                options.jobs = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or("--jobs needs a positive number")?;
            }
            "--lanes" => {
                options.jobs = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|n| (1..=MAX_LANES).contains(n))
                    .ok_or(format!("--lanes needs a number from 1 to {MAX_LANES}"))?;
            }
            "--mem-budget" => {
                options.mem_budget_mb = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or("--mem-budget needs a positive number of MB")?;
            }
            "--shard" => {
                options.shard = args
                    .next()
                    .and_then(|s| s.split_once('/'))
                    .and_then(|(i, n)| Some((i.parse().ok()?, n.parse().ok()?)))
                    .filter(|&(i, n)| 0 < i && i <= n)
                    .ok_or("--shard needs I/N with I from 1 to N")?;
            }
            "--oxt" => {
                let path = args.next().ok_or("--oxt needs a path")?;
                options.oxt = Some(fs::canonicalize(path)?);
            }
            "--java" => options.java = true,
            "--calibrate" => options.calibrate = true,
            _ if arg.starts_with("--") => return Err(USAGE.into()),
            _ => options.filter = arg.replace('\\', "/"),
        }
    }

    Ok(options)
}

fn workspace_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "xtask must live inside the workspace".into())
}

fn geometry_oracle(args: &[String]) -> Result<()> {
    let root = workspace_root()?;
    let jar = build_jar(&root.join("vendor/freerouting"))?;
    let log = root.join("target/geometry-oracle.log");
    fs::create_dir_all(root.join("target"))?;

    let mut command = Command::new(java());
    command
        .arg("-cp")
        .arg(&jar)
        .arg(root.join("xtask/java/GeometryOracle.java"));

    match args {
        [] => command.arg(root.join("oracle/geometry")),
        [cases, seed, out] => command.arg(out).arg(cases).arg(seed),
        _ => return Err(USAGE.into()),
    };

    let output = File::create(&log)?;
    let status = command
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output)
        .status()?;

    if !status.success() {
        return Err(format!("geometry oracle failed: {status}, see {}", log.display()).into());
    }

    Ok(())
}

fn board_load_oracle(program: &str, output: &str) -> Result<()> {
    let root = workspace_root()?;
    let vendor = root.join("vendor/freerouting");
    let jar = build_jar(&vendor)?;

    let status = Command::new(java())
        .arg("-Xmx4g")
        .arg("-Dfreerouting.logging.console.level=ERROR")
        .arg("-cp")
        .arg(&jar)
        .arg(root.join("xtask/java").join(program))
        .arg(root.join(output))
        .args(BOARD_DIRS)
        .current_dir(&vendor)
        .stdin(Stdio::null())
        .status()?;

    if !status.success() {
        return Err(format!("{program} failed: {status}").into());
    }

    Ok(())
}

fn oracle(options: &Options) -> Result<()> {
    let root = workspace_root()?;

    let vendor = root.join("vendor/freerouting");
    let jar = build_jar(&vendor)?;
    let java = java();
    let (out, work, extra_args) = match options.mode {
        Mode::Full => (root.join("oracle"), root.join("target/oracle"), &[][..]),
        Mode::Autoroute => (
            root.join("oracle/autoroute"),
            root.join("target/oracle-autoroute"),
            AUTOROUTE_ONLY,
        ),
        Mode::Optimizer => (
            root.join("oracle/optimizer"),
            root.join("target/oracle-optimizer"),
            OPTIMIZER_ONLY,
        ),
    };

    let paths = Paths {
        out,
        work,
        extra_args,
        vendor,
        java,
        jar,
    };

    let mut boards = Vec::new();

    for dir in BOARD_DIRS {
        collect_dsn(&paths.vendor, Path::new(dir), &mut boards)?;
    }

    boards.retain(|b| slash_path(b).contains(&options.filter));

    if options.mode == Mode::Optimizer {
        let autoroute = root.join("oracle/autoroute");
        boards.retain(|b| quick_autoroute(&autoroute.join(b.with_extension("json"))));
    }

    boards.sort();

    let todo: Vec<&PathBuf> = boards
        .iter()
        .filter(|b| options.force || !paths.has_outcome(b))
        .collect();

    println!(
        "{} boards, {} to route, {} jobs",
        boards.len(),
        todo.len(),
        options.jobs
    );

    route_all(&paths, &todo, options.jobs);

    let mut routed = 0;
    let mut timed_out = 0;
    let mut missing = Vec::new();

    for board in &boards {
        let rejected = paths.rejected(board);

        if rejected.exists() {
            let reason = fs::read_to_string(&rejected).unwrap_or_default();
            println!(
                "rejected: {} ({})",
                slash_path(board),
                reason.trim().replace('\n', ", ")
            );
        } else if paths.has_outcome(board) {
            routed += 1;

            if final_state(&paths.manifest(board)).as_deref() == Some("TIMED_OUT") {
                println!("timed out, not deterministic: {}", slash_path(board));
                timed_out += 1;
            }
        } else {
            println!("missing: {}", slash_path(board));
            missing.push(board);
        }
    }

    println!(
        "{} boards: {routed} routed ({timed_out} timed out), {} rejected by the original, {} missing",
        boards.len(),
        boards.len() - routed - missing.len(),
        missing.len()
    );

    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("{} boards without oracle output", missing.len()).into())
    }
}

fn route_all(paths: &Paths, todo: &[&PathBuf], jobs: usize) {
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);

    thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| {
                while let Some(board) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let started = Instant::now();

                    let outcome = match route(paths, board) {
                        Ok(Some(status)) => status.to_string(),
                        Ok(None) => format!("killed after {}s", KILL_AFTER.as_secs()),
                        Err(e) => format!("error: {e}"),
                    };

                    println!(
                        "[{}/{}] {:.1}s {outcome} {}",
                        done.fetch_add(1, Ordering::Relaxed) + 1,
                        todo.len(),
                        started.elapsed().as_secs_f64(),
                        slash_path(board)
                    );
                }
            });
        }
    });
}

fn route(paths: &Paths, board: &Path) -> Result<Option<ExitStatus>> {
    let ses = paths.ses(board);
    let manifest = paths.manifest(board);
    let rejected = paths.rejected(board);
    let work = paths.work(board);
    let log_path = work.join("stdout.log");

    for stale in [&ses, &manifest, &rejected] {
        if stale.exists() {
            fs::remove_file(stale)?;
        }
    }

    fs::create_dir_all(&work)?;

    if let Some(parent) = ses.parent() {
        fs::create_dir_all(parent)?;
    }

    let log = File::create(&log_path)?;

    let started = Instant::now();
    let child = java_command(paths, board)
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;

    let status = wait_or_kill(child)?;
    record_wall_seconds(&manifest, started.elapsed().as_secs_f64())?;

    if let Some(status) = status
        && !ses.exists()
    {
        fs::write(&rejected, format!("{status}\n{}\n", first_error(&log_path)))?;
    }

    Ok(status)
}

fn java_command(paths: &Paths, board: &Path) -> Command {
    let mut command = Command::new(&paths.java);
    command
        .arg(HEAP)
        .arg("-jar")
        .arg(&paths.jar)
        .arg("-de")
        .arg(paths.vendor.join(board))
        .arg("-do")
        .arg(paths.ses(board))
        .args([
            "--gui.enabled=false",
            "--api_server.enabled=false",
            "--usage_and_diagnostic_data.disable_analytics=true",
            "--router.max_threads=1",
        ])
        .args(paths.extra_args)
        .arg(format!("--router.job_timeout={JOB_TIMEOUT}"))
        .arg(prefixed("--router.result_json=", &paths.manifest(board)))
        // keeps the user's own freerouting.json settings out of the oracle runs
        .arg(prefixed("--user_data_path=", &paths.work(board)))
        .stdin(Stdio::null());

    command
}

fn quick_autoroute(manifest: &Path) -> bool {
    let Some(json) = fs::read_to_string(manifest)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    else {
        return false;
    };
    let seconds = json["phases"]["autorouter"]["duration_seconds"]
        .as_f64()
        .unwrap_or(f64::INFINITY);

    json["final_state"] == "COMPLETED" && seconds <= OPTIMIZER_MAX_AUTOROUTE_SECONDS
}

fn final_state(manifest: &Path) -> Option<String> {
    let text = fs::read_to_string(manifest).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;

    json.get("final_state")?.as_str().map(str::to_string)
}

fn first_error(log: &Path) -> String {
    let text = String::from_utf8_lossy(&fs::read(log).unwrap_or_default()).into_owned();

    text.lines()
        .find_map(|l| l.split_once(" ERROR ").map(|(_, m)| m.trim().to_string()))
        .unwrap_or_default()
}

fn wait_or_kill(mut child: Child) -> std::io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + KILL_AFTER;

    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }

        if Instant::now() > deadline {
            child.kill()?;
            child.wait()?;

            return Ok(None);
        }

        thread::sleep(Duration::from_millis(200));
    }
}

fn build_jar(vendor: &Path) -> Result<PathBuf> {
    let jar = vendor.join("build/libs/freerouting-current-executable.jar");

    // gradle rewrites the jar even when up to date, which breaks JVMs still running from it
    if jar.exists() {
        return Ok(jar);
    }

    let gradlew = vendor.join(if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    });

    let status = Command::new(gradlew)
        .args(["executableJar", "--console=plain", "--quiet"])
        .current_dir(vendor)
        .status()?;

    if !status.success() {
        return Err(format!("gradlew executableJar failed: {status}").into());
    }

    Ok(jar)
}

fn java() -> PathBuf {
    match std::env::var_os("JAVA_HOME") {
        Some(home) => Path::new(&home).join("bin").join("java"),
        None => PathBuf::from("java"),
    }
}

fn collect_dsn(vendor: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = fs::read_dir(vendor.join(dir)).map_err(|e| format!("{}: {e}", dir.display()))?;

    for entry in entries {
        let board = dir.join(entry?.file_name());

        if vendor.join(&board).is_dir() {
            collect_dsn(vendor, &board, out)?;
        } else if board
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dsn"))
        {
            out.push(board);
        }
    }

    Ok(())
}

fn prefixed(prefix: &str, path: &Path) -> OsString {
    let mut arg = OsString::from(prefix);
    arg.push(path);

    arg
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn record_wall_seconds(manifest: &Path, seconds: f64) -> Result<()> {
    let Ok(text) = fs::read_to_string(manifest) else {
        return Ok(());
    };
    let mut json: serde_json::Value = serde_json::from_str(&text)?;
    json["wall_seconds"] = serde_json::json!(seconds);
    fs::write(manifest, serde_json::to_string_pretty(&json)?)?;

    Ok(())
}
