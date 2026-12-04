mod encode;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use serde_json::Value;

const SHOWN_DIFFS: usize = 5;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn oracle_dir() -> PathBuf {
    match std::env::var_os("BOARD_ORACLE") {
        Some(dir) => PathBuf::from(dir),
        None => workspace_root().join("target/board-oracle"),
    }
}

fn collect_json(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("readable oracle directory")
        .map(|e| e.expect("directory entry").path())
        .collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect_json(&path, out);
        } else if path.extension().is_some_and(|e| e == "json") {
            out.push(path);
        }
    }
}

fn first_diff(path: &str, expected: &Value, actual: &Value) -> Option<String> {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => {
            for (key, ev) in e {
                let child = format!("{path}.{key}");

                match a.get(key) {
                    None => return Some(format!("{child}: missing")),
                    Some(av) => {
                        if let Some(diff) = first_diff(&child, ev, av) {
                            return Some(diff);
                        }
                    }
                }
            }

            a.keys()
                .find(|k| !e.contains_key(*k))
                .map(|k| format!("{path}.{k}: unexpected"))
        }
        (Value::Array(e), Value::Array(a)) => {
            for (i, (ev, av)) in e.iter().zip(a).enumerate() {
                if let Some(diff) = first_diff(&format!("{path}[{i}]"), ev, av) {
                    return Some(diff);
                }
            }

            (e.len() != a.len()).then(|| format!("{path}: length {} != {}", e.len(), a.len()))
        }
        _ if expected == actual => None,
        _ => {
            let shorten = |v: &Value| v.to_string().chars().take(200).collect::<String>();

            Some(format!(
                "{path}: expected {} got {}",
                shorten(expected),
                shorten(actual)
            ))
        }
    }
}

struct Outcome {
    board: String,
    section_diffs: Vec<(String, Option<String>)>,
}

fn check_board(oracle_root: &Path, oracle_file: &Path) -> Outcome {
    let relative = oracle_file
        .strip_prefix(oracle_root)
        .expect("oracle file below root")
        .with_extension("dsn");
    let board = relative.to_string_lossy().replace('\\', "/");
    let dsn = workspace_root().join("vendor/freerouting").join(&relative);
    let expected: Value =
        serde_json::from_str(&std::fs::read_to_string(oracle_file).expect("readable oracle file"))
            .expect("oracle json");
    let bytes = std::fs::read(&dsn).unwrap_or_else(|e| panic!("{}: {e}", dsn.display()));
    let name = dsn.file_name().map(|n| n.to_string_lossy().into_owned());
    let result = std::panic::catch_unwind(|| {
        encode::encode(&oxitrace_io::read_board(&bytes, name.as_deref()))
    });
    let actual = match result {
        Ok(actual) => actual,
        Err(e) => {
            let message = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();

            return Outcome {
                board,
                section_diffs: vec![("panic".to_string(), Some(message))],
            };
        }
    };
    let Value::Object(expected) = expected else {
        panic!("{board}: oracle is not an object");
    };
    let section_diffs: Vec<(String, Option<String>)> = expected
        .iter()
        .map(|(key, ev)| {
            let diff = match actual.get(key) {
                None => Some(format!("{key}: missing")),
                Some(av) => first_diff(key, ev, av),
            };

            (key.clone(), diff)
        })
        .collect();

    if section_diffs.iter().any(|(_, d)| d.is_some()) {
        let dump = workspace_root()
            .join("target/board-oracle-actual")
            .join(relative.with_extension("json"));
        std::fs::create_dir_all(dump.parent().expect("dump parent")).expect("dump directory");
        std::fs::write(&dump, actual.to_string()).expect("dump written");
    }

    Outcome {
        board,
        section_diffs,
    }
}

#[test]
fn boards_match_java_oracle() {
    let started = Instant::now();
    let root = oracle_dir();

    assert!(
        root.is_dir(),
        "board oracle missing at {}; generate it from vendor/freerouting with: \
         java -Xmx4g -Dfreerouting.logging.console.level=ERROR -cp \
         build/libs/freerouting-current-executable.jar ../../xtask/java/BoardOracle.java \
         ../../target/board-oracle fixtures examples (JDK 25)",
        root.display()
    );

    let mut files = Vec::new();
    collect_json(&root, &mut files);
    assert!(!files.is_empty(), "no oracle files in {}", root.display());

    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());

    std::thread::scope(|s| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(64 * 1024 * 1024)
                .spawn_scoped(s, || {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(file) = files.get(i) else {
                            break;
                        };
                        let outcome = check_board(&root, file);
                        outcomes.lock().expect("outcomes").push(outcome);
                    }
                })
                .expect("worker thread");
        }
    });

    let mut outcomes = outcomes.into_inner().expect("outcomes");
    outcomes.sort_by(|a, b| a.board.cmp(&b.board));

    let mut failing: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();

    for outcome in &outcomes {
        for (section, diff) in &outcome.section_diffs {
            *totals.entry(section.clone()).or_default() += 1;

            if let Some(diff) = diff {
                failing
                    .entry(section.clone())
                    .or_default()
                    .push((outcome.board.clone(), diff.clone()));
            }
        }
    }

    let mut report = String::new();

    for (section, total) in &totals {
        let failures = failing.get(section).map_or(0, Vec::len);
        report.push_str(&format!(
            "{section}: {} / {total} match\n",
            total - failures
        ));

        for (board, diff) in failing.get(section).into_iter().flatten().take(SHOWN_DIFFS) {
            report.push_str(&format!("  {board}: {diff}\n"));
        }
    }

    report.push_str(&format!(
        "{} boards in {:.1}s\n",
        outcomes.len(),
        started.elapsed().as_secs_f64()
    ));
    println!("{report}");

    assert!(failing.is_empty(), "board oracle mismatches:\n{report}");
}
