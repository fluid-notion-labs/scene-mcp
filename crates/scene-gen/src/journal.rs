//! Task journal: submitted generation tasks, so status survives the CLI.
//!
//! `scene-gen massing` writes a record as soon as the backend accepts a
//! task (before polling), so a killed CLI never loses a billed task id.
//! `scene-gen status` reads the journal and queries the backend for
//! live state. Default path `tmp/gen-tasks.json` (repo scratch).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Result;

#[derive(Serialize, Deserialize, Clone)]
pub struct TaskEntry {
    pub backend: String,
    pub task_id: String,
    /// "image" or "multi-image" — determines the status endpoint.
    pub kind: String,
    pub images: Vec<String>,
    pub created_ms: u64,
}

pub fn path() -> PathBuf {
    PathBuf::from("tmp/gen-tasks.json")
}

pub fn record(backend: &str, task_id: &str, kind: &str, images: &[String]) -> Result<()> {
    let entry = TaskEntry {
        backend: backend.into(),
        task_id: task_id.into(),
        kind: kind.into(),
        images: images.to_vec(),
        created_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    };
    let mut all = load()?;
    all.push(entry);
    if let Some(parent) = path().parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(path(), serde_json::to_string_pretty(&all)?)?;
    Ok(())
}

pub fn load() -> Result<Vec<TaskEntry>> {
    let p = path();
    if !p.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&p)?;
    let entries = serde_json::from_str(&text).or_else(|_| {
        // torn final write: retry without the last top-level entry
        let trimmed = text.trim_end().trim_end_matches(',').to_string();
        serde_json::from_str(&trimmed)
    })?;
    Ok(entries)
}
