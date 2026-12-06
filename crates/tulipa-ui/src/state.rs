//! Application state shared by request handlers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use duckdb::{AccessMode, Config, Connection};
use serde_json::{json, Value};

use crate::jobs::Job;
use crate::util::{ApiError, ApiResult};

/// Settings persisted between sessions.
#[derive(Clone, Debug)]
pub struct Settings {
    pub runs_dir: PathBuf,
    /// Input folders added by the user, in the order they were added.
    pub datasets: Vec<PathBuf>,
}

impl Settings {
    fn to_json(&self) -> Value {
        json!({
            "runsDir": self.runs_dir,
            "datasets": self.datasets,
        })
    }

    fn from_json(value: &Value, defaults: Settings) -> Settings {
        let runs_dir = value
            .get("runsDir")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or(defaults.runs_dir);
        let datasets = value
            .get("datasets")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        Settings { runs_dir, datasets }
    }
}

pub struct AppState {
    /// Folder for settings and extracted examples.
    pub data_dir: PathBuf,
    settings: Mutex<Settings>,
    pub jobs: Mutex<HashMap<String, Arc<Mutex<Job>>>>,
    started: Instant,
}

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn default_data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("TULIPA_UI_DATA_DIR") {
        return PathBuf::from(path);
    }
    if cfg!(windows) {
        if let Some(app_data) = std::env::var_os("APPDATA") {
            return PathBuf::from(app_data).join("Tulipa");
        }
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
        .join("tulipa")
}

fn default_runs_dir() -> PathBuf {
    let documents = home_dir().join("Documents");
    let base = if documents.is_dir() { documents } else { home_dir() };
    base.join("Tulipa").join("runs")
}

impl AppState {
    pub fn load() -> Arc<Self> {
        Self::with_data_dir(default_data_dir())
    }

    pub fn with_data_dir(data_dir: PathBuf) -> Arc<Self> {
        let defaults = Settings {
            runs_dir: default_runs_dir(),
            datasets: Vec::new(),
        };
        let settings = std::fs::read(data_dir.join("ui-settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map(|value| Settings::from_json(&value, defaults.clone()))
            .unwrap_or(defaults);
        Arc::new(Self {
            data_dir,
            settings: Mutex::new(settings),
            jobs: Mutex::new(HashMap::new()),
            started: Instant::now(),
        })
    }

    pub fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> ApiResult<()> {
        let snapshot = {
            let mut settings = self.settings();
            change(&mut settings);
            settings.clone()
        };
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::write(
            self.data_dir.join("ui-settings.json"),
            serde_json::to_vec_pretty(&snapshot.to_json())?,
        )?;
        Ok(())
    }

    pub fn settings_json(&self) -> Value {
        self.settings().to_json()
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.settings().runs_dir.clone()
    }

    pub fn status(&self) -> Value {
        json!({
            "state": "ready",
            "stage": "ready",
            "message": "Tulipa is ready.",
            "progress": 1.0,
            "error": "",
            "elapsedSec": (self.started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        })
    }

    /// Folder of a run, validated to stay inside the runs folder.
    pub fn run_dir(&self, run_id: &str) -> ApiResult<PathBuf> {
        let relative = Path::new(run_id);
        let safe = !run_id.is_empty()
            && relative.components().all(|component| {
                matches!(component, std::path::Component::Normal(_))
            });
        if !safe {
            return Err(ApiError::bad_request(format!("invalid run id: {run_id}")));
        }
        Ok(self.runs_dir().join(relative))
    }

    /// Path of a run's `results.duckdb`.
    pub fn run_database(&self, run_id: &str) -> ApiResult<PathBuf> {
        let path = self.run_dir(run_id)?.join("results.duckdb");
        if path.is_file() {
            Ok(path)
        } else {
            Err(ApiError::not_found(format!("run not found: {run_id}")))
        }
    }

    /// Open a run's results read-only.
    pub fn open_run(&self, run_id: &str) -> ApiResult<Connection> {
        open_read_only(&self.run_database(run_id)?)
    }
}

pub fn open_read_only(path: &Path) -> ApiResult<Connection> {
    let config = Config::default().access_mode(AccessMode::ReadOnly)?;
    Ok(Connection::open_with_flags(path, config)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_run_ids_outside_the_runs_folder() {
        let state = AppState::with_data_dir(std::env::temp_dir().join("tulipa-ui-state-test"));
        assert!(state.run_dir("../x").is_err());
        assert!(state.run_dir("C:\\x").is_err());
        assert!(state.run_dir("campaign/variant-1").is_ok());
    }
}
