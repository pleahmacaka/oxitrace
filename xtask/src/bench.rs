use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Result, workspace_root};
use oxitrace_router::net_incompletes::incomplete_count;

use crate::quality::{Metrics, build_oxt, load, metrics, run_sampled};
use crate::tscircuit;

const MAX_SECONDS: u64 = 30 * 60;

const BOARDS: [&str; 20] = [
    "DAC2020_boards/DAC2020_bm01",
    "DAC2020_boards/DAC2020_bm02",
    "DAC2020_boards/DAC2020_bm04",
    "DAC2020_boards/DAC2020_bm05",
    "DAC2020_boards/DAC2020_bm06",
    "DAC2020_boards/DAC2020_bm07",
    "DAC2020_boards/DAC2020_bm08",
    "DAC2020_boards/DAC2020_bm09",
    "DAC2020_boards/DAC2020_bm10",
    "DAC2020_boards/DAC2020_bm11",
    "KiCad_10_demos/CM5_MINIMA_3",
    "KiCad_10_demos/StickHub",
    "KiCad_10_demos/complex_hierarchy",
    "KiCad_10_demos/ecc83-pp",
    "KiCad_10_demos/ecc83-pp_v2",
    "KiCad_10_demos/interf_u",
    "KiCad_10_demos/multichannel_mixer-unrouted",
    "KiCad_10_demos/multichannel_mixer",
    "KiCad_10_demos/pic_programmer",
    "KiCad_10_demos/sonde xilinx",
];

struct Side {
    seconds: f64,
    peak_mb: f64,
    metrics: Option<Metrics>,
}

impl Side {
    fn cells(&self) -> String {
        let m = self.metrics.unwrap_or_default();
        let known = self.metrics.is_some();
        let num = |v: i64| if known { v.to_string() } else { "-".into() };

        format!(
            "{:.3}\t{:.0}\t{}\t{}\t{}\t{}",
            self.seconds,
            self.peak_mb,
            num(m.unrouted),
            num(m.vias),
            if known {
                format!("{:.1}", m.length_mm)
            } else {
                "-".into()
            },
            num(m.violations),
        )
    }
}

fn run(mut command: Command, ses: &Path, log: &Path) -> Result<(f64, f64)> {
    if ses.exists() {
        fs::remove_file(ses)?;
    }

    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(log)?);
    let (seconds, peak_mb, _) = run_sampled(&mut command)?;

    Ok((seconds, peak_mb))
}

fn side(dsn: &Path, ses: &Path, (seconds, peak_mb): (f64, f64)) -> Side {
    Side {
        seconds,
        peak_mb,
        metrics: metrics(dsn, ses).ok(),
    }
}

fn input_open(dsn: &Path) -> Result<i64> {
    let (board, ..) = load(dsn)?;

    Ok(i64::from(incomplete_count(&board)))
}

fn log_seconds(line: &str) -> Option<f64> {
    line.split_whitespace()
        .next()?
        .strip_suffix('s')?
        .parse()
        .ok()
}

fn done_seconds(log: &Path) -> Option<f64> {
    fs::read_to_string(log)
        .ok()?
        .lines()
        .filter(|line| line.contains("done:"))
        .find_map(log_seconds)
}

fn fixed_seconds(oxt: &Path, dsn: &Path, ses: &Path, log: &Path) -> Result<f64> {
    let mut command = Command::new(oxt);
    command
        .arg("-de")
        .arg(dsn)
        .arg("-do")
        .arg(ses)
        .arg("--router.enabled=false");
    let (wall, _) = run(command, ses, log)?;

    Ok((wall - done_seconds(log).unwrap_or(0.0)).max(0.0))
}

fn reach_seconds(log: &Path, open: i64, fixed: f64) -> Option<f64> {
    let text = fs::read_to_string(log).ok()?;
    let reached = text.lines().find_map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [.., count, "unrouted"] = words.as_slice() else {
            return None;
        };
        let count: i64 = count.parse().ok()?;

        (count <= open).then(|| log_seconds(line)).flatten()
    })?;

    Some(reached + fixed)
}

const USAGE: &str = "usage: bench [--fastroute PATH] [--topola PATH] [--tscircuit PATH] [FILTER]";

fn competitor(tool: &str, path: &str, dsn: &Path, ses: &Path) -> Command {
    let mut command = Command::new(path);

    match tool {
        "fr" => command
            .arg("-de")
            .arg(dsn)
            .arg("-do")
            .arg(ses)
            .arg(format!("--max-time={MAX_SECONDS}")),
        "tsc" => command
            .arg(ses.with_extension("srj.json"))
            .arg(ses.with_extension("out.json"))
            .arg(MAX_SECONDS.to_string()),
        _ => command
            .arg(dsn)
            .arg("-o")
            .arg(ses)
            .arg("--multilayer")
            .arg("--skip-nets=")
            .arg(format!("--wall-timeout={MAX_SECONDS}")),
    };

    command
}

fn run_competitor(tool: &str, bin: &str, dsn: &Path, ses: &Path, log: &Path) -> Result<Side> {
    if tool != "tsc" {
        return Ok(side(
            dsn,
            ses,
            run(competitor(tool, bin, dsn, ses), ses, log)?,
        ));
    }

    let routed = ses.with_extension("out.json");

    if routed.exists() {
        fs::remove_file(&routed)?;
    }

    tscircuit::export(dsn, &ses.with_extension("srj.json"))?;
    let timing = run(competitor(tool, bin, dsn, ses), ses, log)?;

    if let Err(error) = tscircuit::import(dsn, &routed, ses) {
        eprintln!("{}: {error}", routed.display());
    }

    Ok(side(dsn, ses, timing))
}

fn columns(tool: &str) -> String {
    ["s", "mb", "open", "vias", "mm", "drc"]
        .map(|c| format!("{tool}_{c}"))
        .join("\t")
}

pub fn bench(args: &[String]) -> Result<()> {
    let mut tools: Vec<(&str, &str)> = Vec::new();
    let mut filter = "";
    let mut rest = args.iter();

    while let Some(arg) = rest.next() {
        let tool = match arg.as_str() {
            "--fastroute" => "fr",
            "--topola" => "topola",
            "--tscircuit" => "tsc",
            other => {
                filter = other;
                continue;
            }
        };
        let path = rest.next().ok_or(USAGE)?;

        tools.push((tool, path));
    }

    let root = workspace_root()?;
    let oxt = build_oxt(&root)?;
    let fixtures = root.join("vendor/freerouting/scripts/benchmark/fixtures");
    let out = root.join("target/bench");
    let header = ["board".to_string(), columns("oxt")]
        .into_iter()
        .chain(
            tools
                .iter()
                .map(|(tool, _)| format!("{}\toxt_s_at_{tool}_open", columns(tool))),
        )
        .collect::<Vec<_>>();
    let mut lines = vec![header.join("\t")];

    for board in BOARDS.iter().filter(|b| b.contains(filter)) {
        let dsn = fixtures.join(format!("{board}.dsn"));
        let name = Path::new(board)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let path = |suffix: &str| -> PathBuf { out.join(format!("{name}.{suffix}")) };
        fs::create_dir_all(&out)?;
        let input_open = input_open(&dsn).ok();
        let fixed = fixed_seconds(&oxt, &dsn, &path("load.ses"), &path("load.log"))?;

        let mut ours = Command::new(&oxt);
        ours.arg("-de")
            .arg(&dsn)
            .arg("-do")
            .arg(path("oxt.ses"))
            .arg(format!("--router.job_timeout=00:{}:00", MAX_SECONDS / 60));
        let our_side = side(
            &dsn,
            &path("oxt.ses"),
            run(ours, &path("oxt.ses"), &path("oxt.log"))?,
        );
        let mut cells = vec![name.to_string(), our_side.cells()];

        for (tool, bin) in &tools {
            let ses = path(&format!("{tool}.ses"));
            let log = path(&format!("{tool}.log"));

            let theirs = run_competitor(tool, bin, &dsn, &ses, &log)?;
            let reach = theirs.metrics.and_then(|m| {
                if input_open.is_some_and(|open| open <= m.unrouted) {
                    return Some(0.0);
                }

                reach_seconds(&path("oxt.log"), m.unrouted, fixed).or_else(|| {
                    our_side
                        .metrics
                        .filter(|o| o.unrouted <= m.unrouted)
                        .map(|_| our_side.seconds)
                })
            });

            cells.push(theirs.cells());
            cells.push(reach.map_or("-".into(), |s| format!("{s:.3}")));
        }

        let line = cells.join("\t");
        println!("{line}");
        lines.push(line);
    }

    fs::write(out.join("bench.tsv"), lines.join("\n") + "\n")?;

    Ok(())
}
