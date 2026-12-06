use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Result, workspace_root};
use crate::quality::{Metrics, build_oxt, metrics, run_sampled};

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
            "{:.1}\t{:.0}\t{}\t{}\t{}\t{}",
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

fn run(mut command: Command, dsn: &Path, ses: &Path, log: &Path) -> Result<Side> {
    if ses.exists() {
        fs::remove_file(ses)?;
    }

    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(log)?);
    let (seconds, peak_mb, _) = run_sampled(&mut command)?;

    Ok(Side {
        seconds,
        peak_mb,
        metrics: metrics(dsn, ses).ok(),
    })
}

pub fn bench(args: &[String]) -> Result<()> {
    let [flag, fastroute, rest @ ..] = args else {
        return Err("usage: bench --fastroute PATH [FILTER]".into());
    };

    if flag != "--fastroute" {
        return Err("usage: bench --fastroute PATH [FILTER]".into());
    }

    let filter = rest.first().map_or("", String::as_str);
    let root = workspace_root()?;
    let oxt = build_oxt(&root)?;
    let fixtures = root.join("vendor/freerouting/scripts/benchmark/fixtures");
    let out = root.join("target/bench");
    let mut lines = vec![
        "board\toxt_s\toxt_mb\toxt_open\toxt_vias\toxt_mm\toxt_drc\tfr_s\tfr_mb\tfr_open\tfr_vias\tfr_mm\tfr_drc"
            .to_string(),
    ];

    for board in BOARDS.iter().filter(|b| b.contains(filter)) {
        let dsn = fixtures.join(format!("{board}.dsn"));
        let name = Path::new(board)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let path = |suffix: &str| -> PathBuf { out.join(format!("{name}.{suffix}")) };
        fs::create_dir_all(&out)?;

        let mut ours = Command::new(&oxt);
        ours.arg("-de")
            .arg(&dsn)
            .arg("-do")
            .arg(path("oxt.ses"))
            .arg(format!("--router.job_timeout=00:{}:00", MAX_SECONDS / 60));
        let ours = run(ours, &dsn, &path("oxt.ses"), &path("oxt.log"))?;

        let mut theirs = Command::new(fastroute);
        theirs
            .arg("-de")
            .arg(&dsn)
            .arg("-do")
            .arg(path("fr.ses"))
            .arg(format!("--max-time={MAX_SECONDS}"));
        let theirs = run(theirs, &dsn, &path("fr.ses"), &path("fr.log"))?;

        let line = format!("{name}\t{}\t{}", ours.cells(), theirs.cells());
        println!("{line}");
        lines.push(line);
    }

    fs::write(out.join("bench.tsv"), lines.join("\n") + "\n")?;

    Ok(())
}
