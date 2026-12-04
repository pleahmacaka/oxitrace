use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobRecord {
    pub job: u64,
    pub name: String,
    pub state: String,
    pub started_unix_seconds: u64,
    pub duration_seconds: f64,
    pub passes: i32,
    pub unrouted: Option<i32>,
    pub stop_reason: Option<String>,
    pub failure: Option<String>,
}

pub trait AnalyticsSink: Send + Sync {
    fn record(&self, record: &JobRecord);
}

pub struct NullSink;

impl AnalyticsSink for NullSink {
    fn record(&self, _record: &JobRecord) {}
}

pub struct JsonlSink {
    path: PathBuf,
    lock: Mutex<()>,
}

impl JsonlSink {
    pub fn new(dir: &Path) -> io::Result<JsonlSink> {
        fs::create_dir_all(dir)?;

        Ok(JsonlSink {
            path: dir.join("jobs.jsonl"),
            lock: Mutex::new(()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn append(&self, record: &JobRecord) -> io::Result<()> {
        let mut line = serde_json::to_vec(record).map_err(io::Error::other)?;
        line.push(b'\n');

        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());

        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?
            .write_all(&line)
    }
}

impl AnalyticsSink for JsonlSink {
    fn record(&self, record: &JobRecord) {
        let _ = self.append(record);
    }
}

pub fn default_data_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("oxitrace"))
}

pub fn read_records(path: &Path) -> io::Result<Vec<JobRecord>> {
    fs::read_to_string(path)?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(io::Error::other))
        .collect()
}
