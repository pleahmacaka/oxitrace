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

const USAGE: &str =
    "usage: bench [--runs N] [--fastroute PATH] [--topola PATH] [--tscircuit PATH] [FILTER]";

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

fn median_index<T>(values: &[T], key: impl Fn(&T) -> f64) -> usize {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| key(&values[a]).total_cmp(&key(&values[b])));

    order[(order.len() - 1) / 2]
}

fn columns(tool: &str) -> String {
    ["s", "mb", "open", "vias", "mm", "drc"]
        .map(|c| format!("{tool}_{c}"))
        .join("\t")
}

pub fn bench(args: &[String]) -> Result<()> {
    let mut tools: Vec<(&str, &str)> = Vec::new();
    let mut filter = "";
    let mut runs = 1;
    let mut rest = args.iter();

    while let Some(arg) = rest.next() {
        let tool = match arg.as_str() {
            "--runs" => {
                runs = rest
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|&n| n > 0)
                    .ok_or(USAGE)?;

                continue;
            }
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
    println!("{}", lines[0]);

    for board in BOARDS.iter().filter(|b| b.contains(filter)) {
        let dsn = fixtures.join(format!("{board}.dsn"));
        let name = Path::new(board)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let path = |suffix: &str| -> PathBuf { out.join(format!("{name}.{suffix}")) };
        fs::create_dir_all(&out)?;
        let input_open = input_open(&dsn).ok();
        let mut ours = Vec::new();

        for i in 0..runs {
            let fixed = fixed_seconds(&oxt, &dsn, &path("load.ses"), &path("load.log"))?;
            let ses = path(&format!("oxt.{i}.ses"));
            let log = path(&format!("oxt.{i}.log"));
            let mut command = Command::new(&oxt);
            command
                .arg("-de")
                .arg(&dsn)
                .arg("-do")
                .arg(&ses)
                .arg(format!("--router.job_timeout=00:{}:00", MAX_SECONDS / 60));
            let timing = run(command, &ses, &log)?;

            ours.push((side(&dsn, &ses, timing), log, fixed));
        }

        let our_side = &ours[median_index(&ours, |(s, ..)| s.seconds)].0;
        let mut cells = vec![name.to_string(), our_side.cells()];

        for (tool, bin) in &tools {
            let mut theirs = Vec::new();

            for i in 0..runs {
                let ses = path(&format!("{tool}.{i}.ses"));
                let log = path(&format!("{tool}.{i}.log"));

                theirs.push(run_competitor(tool, bin, &dsn, &ses, &log)?);
            }

            let theirs = &theirs[median_index(&theirs, |s| s.seconds)];
            let reach = theirs.metrics.and_then(|m| {
                if input_open.is_some_and(|open| open <= m.unrouted) {
                    return Some(0.0);
                }

                let reaches: Vec<f64> = ours
                    .iter()
                    .map(|(side, log, fixed)| {
                        reach_seconds(log, m.unrouted, *fixed)
                            .or_else(|| {
                                side.metrics
                                    .filter(|o| o.unrouted <= m.unrouted)
                                    .map(|_| side.seconds)
                            })
                            .unwrap_or(f64::INFINITY)
                    })
                    .collect();

                Some(reaches[median_index(&reaches, |&s| s)]).filter(|s| s.is_finite())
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
