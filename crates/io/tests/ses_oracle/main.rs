use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use oxitrace_io::{BoardReadResult, read_board, write_ses};

const SHOWN_DIFFS: usize = 8;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn oracle_dir() -> PathBuf {
    match std::env::var_os("SES_ORACLE") {
        Some(dir) => PathBuf::from(dir),
        None => workspace_root().join("target/ses-oracle"),
    }
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("readable oracle directory")
        .map(|e| e.expect("directory entry").path())
        .collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "ses" || e == "error") {
            out.push(path);
        }
    }
}

fn rust_ses(dsn: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(dsn).map_err(|e| format!("{}: {e}", dsn.display()))?;
    let file_name = dsn
        .file_name()
        .expect("dsn file name")
        .to_string_lossy()
        .into_owned();
    let design_name = match file_name.rfind('.') {
        Some(dot) => &file_name[..dot],
        None => &file_name,
    };

    match read_board(&bytes, Some(&file_name)) {
        BoardReadResult::Success { board, parser, .. } => {
            write_ses(&board, &parser, design_name).map_err(|e| e.to_string())
        }
        BoardReadResult::OutlineMissing { .. } => Err("OutlineMissing".to_string()),
        BoardReadResult::ParseError { .. } => Err("ParseError".to_string()),
    }
}

fn first_difference(expected: &[u8], actual: &[u8]) -> String {
    let expected = String::from_utf8_lossy(expected);
    let actual = String::from_utf8_lossy(actual);

    for (line, (e, a)) in expected.lines().zip(actual.lines()).enumerate() {
        if e != a {
            return format!("line {}: expected {e:?} got {a:?}", line + 1);
        }
    }

    format!("length {} != {} bytes", expected.len(), actual.len())
}

fn check(root: &Path, file: &Path) -> Option<String> {
    let relative = file.strip_prefix(root).expect("oracle file below root");
    let dsn = workspace_root()
        .join("vendor/freerouting")
        .join(relative.with_extension("dsn"));
    let expected = std::fs::read(file).expect("readable oracle file");
    let java_failed = file.extension().is_some_and(|e| e == "error");
    let result = std::panic::catch_unwind(|| rust_ses(&dsn));

    let diff = match (java_failed, result) {
        (_, Err(_)) => Some("panic".to_string()),
        (true, Ok(Err(_))) => None,
        (true, Ok(Ok(_))) => Some(format!(
            "java failed ({}) but rust wrote SES",
            String::from_utf8_lossy(&expected)
        )),
        (false, Ok(Err(e))) => Some(format!("rust failed: {e}")),
        (false, Ok(Ok(actual))) => {
            (actual != expected).then(|| first_difference(&expected, &actual))
        }
    };

    diff.map(|d| format!("{}: {d}", relative.display()))
}

#[test]
fn ses_matches_java_oracle() {
    let root = oracle_dir();

    assert!(
        root.is_dir(),
        "SES oracle missing at {}; generate it with `cargo xtask ses-oracle` (JAVA_HOME = JDK 25)",
        root.display()
    );

    let mut files = Vec::new();
    collect(&root, &mut files);
    assert!(!files.is_empty(), "no oracle files in {}", root.display());

    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());

    std::thread::scope(|s| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(64 * 1024 * 1024)
                .spawn_scoped(s, || {
                    while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if let Some(failure) = check(&root, file) {
                            failures.lock().expect("failures").push(failure);
                        }
                    }
                })
                .expect("worker thread");
        }
    });

    let mut failures = failures.into_inner().expect("failures");
    failures.sort();

    assert!(
        failures.is_empty(),
        "{} / {} boards differ from the Java SES writer:\n{}",
        failures.len(),
        files.len(),
        failures
            .iter()
            .take(SHOWN_DIFFS)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
