//! Input datasets: bundled examples and folders chosen by the user.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use duckdb::Connection;
use include_dir::{include_dir, Dir};
use serde_json::{json, Value};

use crate::api::Request;
use crate::state::AppState;
use crate::util::{sql_ident, sql_string, ApiError, ApiResult};

static EXAMPLES: &[(&str, &str, &str, Dir<'static>)] = &[
    (
        "tiny",
        "Tiny",
        "Small single-year system with three representative days.",
        include_dir!("$CARGO_MANIFEST_DIR/../../tests/fixtures/Tiny"),
    ),
    (
        "rolling-horizon",
        "Rolling Horizon",
        "One chronological week of hourly profiles; suitable for trying representative-period clustering.",
        include_dir!("$CARGO_MANIFEST_DIR/../../tests/fixtures/Rolling Horizon"),
    ),
    (
        "multi-year",
        "Multi-year investments",
        "Investment pathway over several milestone years.",
        include_dir!("$CARGO_MANIFEST_DIR/../../tests/fixtures/Multi-year Investments"),
    ),
    (
        "norse",
        "Norse",
        "Nordic multi-region example with storage and transport.",
        include_dir!("$CARGO_MANIFEST_DIR/../../tests/fixtures/Norse"),
    ),
    (
        "storage",
        "Storage",
        "Seasonal and short-term storage example.",
        include_dir!("$CARGO_MANIFEST_DIR/../../tests/fixtures/Storage"),
    ),
    (
        "variable-resolution",
        "Variable resolution",
        "Assets and flows with different time resolutions.",
        include_dir!("$CARGO_MANIFEST_DIR/../../tests/fixtures/Variable Resolution"),
    ),
];

#[derive(Clone, Debug)]
pub struct Dataset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub example: bool,
}

/// What an input folder contains, cached per folder until a file changes.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub years: Vec<i64>,
    /// Chronological (unclustered) profiles are available for clustering.
    pub clusterable: bool,
    pub error: Option<String>,
}

fn examples_dir(state: &AppState) -> PathBuf {
    state.data_dir.join("examples")
}

/// Bundled examples are written to the data folder on first use so the
/// model and the review views can read them like any other folder.
fn ensure_examples(state: &AppState) {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        for (slug, _, _, dir) in EXAMPLES {
            let target = examples_dir(state).join(slug);
            if target.join("asset.csv").is_file() {
                continue;
            }
            if std::fs::create_dir_all(&target).is_ok() {
                let _ = dir.extract(&target);
            }
        }
    });
}

pub fn all(state: &AppState) -> Vec<Dataset> {
    ensure_examples(state);
    let mut datasets: Vec<Dataset> = state
        .settings()
        .datasets
        .iter()
        .map(|path| Dataset {
            id: path.display().to_string(),
            name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            description: path.display().to_string(),
            path: path.clone(),
            example: false,
        })
        .collect();
    datasets.extend(EXAMPLES.iter().map(|(slug, name, description, _)| Dataset {
        id: format!("example:{slug}"),
        name: format!("Example: {name}"),
        description: (*description).to_owned(),
        path: examples_dir(state).join(slug),
        example: true,
    }));
    datasets
}

/// Find a dataset by id. Absolute folder paths are accepted too, which lets
/// scenario campaigns run prepared variant folders.
pub fn find(state: &AppState, id: &str) -> ApiResult<Dataset> {
    if let Some(dataset) = all(state).into_iter().find(|dataset| dataset.id == id) {
        return Ok(dataset);
    }
    let path = PathBuf::from(id);
    if path.is_absolute() && path.is_dir() {
        return Ok(Dataset {
            id: id.to_owned(),
            name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            description: id.to_owned(),
            path,
            example: false,
        });
    }
    Err(ApiError::bad_request(format!("unknown dataset: {id}")))
}

fn newest_change(path: &Path) -> Option<SystemTime> {
    std::fs::read_dir(path)
        .ok()?
        .flatten()
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max()
}

pub fn summary(path: &Path) -> Summary {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (Option<SystemTime>, Summary)>>> =
        OnceLock::new();
    let changed = newest_change(path);
    let cache = CACHE.get_or_init(Default::default);
    if let Some((stamp, summary)) = cache.lock().unwrap().get(path) {
        if *stamp == changed {
            return summary.clone();
        }
    }
    let summary = InputData::open(path)
        .and_then(|input| summarize(input.connection()))
        .unwrap_or_else(|error| Summary {
            error: Some(error.message),
            ..Summary::default()
        });
    cache
        .lock()
        .unwrap()
        .insert(path.to_owned(), (changed, summary.clone()));
    summary
}

fn summarize(connection: &Connection) -> ApiResult<Summary> {
    let mut years = Vec::new();
    for table in ["rep_periods_data", "timeframe_data", "asset_milestone", "profiles"] {
        if crate::util::table_exists(connection, table)
            && crate::util::table_columns(connection, table)
                .iter()
                .any(|column| column == "milestone_year")
        {
            let mut statement = connection.prepare(&format!(
                "SELECT DISTINCT CAST(milestone_year AS BIGINT) FROM {} ORDER BY 1",
                sql_ident(table)
            ))?;
            years = statement
                .query_map([], |row| row.get::<_, i64>(0))?
                .collect::<Result<_, _>>()?;
            break;
        }
    }
    Ok(Summary {
        years,
        clusterable: crate::temporal::chronological_source(connection)?.is_some(),
        error: None,
    })
}

pub fn describe(dataset: &Dataset) -> Value {
    let summary = summary(&dataset.path);
    let description = match &summary.error {
        Some(error) => format!("{} (could not be read: {error})", dataset.description),
        None => dataset.description.clone(),
    };
    json!({
        "id": dataset.id,
        "name": dataset.name,
        "label": dataset.name,
        "description": description,
        "scope": if dataset.example { "example" } else { "folder" },
        "years": summary.years,
        "fullYear": summary.clusterable,
        "sourceBacked": false,
        "singleYearOnly": false,
        "reviewable": summary.error.is_none(),
        "technical": false,
        "recommended": !dataset.example,
        "example": dataset.example,
        "path": dataset.path.display().to_string(),
    })
}

pub fn options(state: &AppState) -> Vec<Value> {
    all(state).iter().map(describe).collect()
}

/// Whether a folder looks like Tulipa input (CSV files including `asset`).
pub fn validate_folder(path: &Path) -> ApiResult<()> {
    if !path.is_dir() {
        return Err(ApiError::bad_request(format!("{} is not a folder", path.display())));
    }
    if !path.join("asset.csv").is_file() {
        return Err(ApiError::bad_request(format!(
            "{} does not contain Tulipa input files (asset.csv was not found)",
            path.display()
        )));
    }
    Ok(())
}

fn pick_folder(title: &str, start: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title(title);
    if let Some(start) = start.filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(start);
    }
    dialog.pick_folder()
}

pub fn add_folder(state: &Arc<AppState>, request: &Request) -> ApiResult {
    let body = request.json()?;
    let path = match body.get("path").and_then(Value::as_str) {
        Some(path) => PathBuf::from(path),
        None => match pick_folder("Choose a Tulipa input folder", None) {
            Some(path) => path,
            None => return Ok(json!({ "cancelled": true, "datasets": options(state) })),
        },
    };
    validate_folder(&path)?;
    let id = path.display().to_string();
    state.update_settings(|settings| {
        if !settings.datasets.contains(&path) {
            settings.datasets.insert(0, path.clone());
        }
    })?;
    Ok(json!({ "added": id, "datasets": options(state) }))
}

pub fn remove_folder(state: &Arc<AppState>, request: &Request) -> ApiResult {
    let body = request.json()?;
    let id = body
        .get("dataset")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("missing dataset"))?;
    state.update_settings(|settings| settings.datasets.retain(|path| path.display().to_string() != id))?;
    Ok(json!({ "datasets": options(state) }))
}

pub fn choose_runs_dir(state: &Arc<AppState>, ) -> ApiResult {
    let current = state.runs_dir();
    if let Some(path) = pick_folder("Choose where Tulipa saves results", Some(&current)) {
        state.update_settings(|settings| settings.runs_dir = path)?;
    }
    Ok(state.settings_json())
}

/// Show a dataset, run or the runs folder in the file manager.
pub fn open_in_explorer(state: &Arc<AppState>, request: &Request) -> ApiResult {
    let body = request.json()?;
    let path = if let Some(run) = body.get("run").and_then(Value::as_str) {
        state.run_dir(run)?
    } else if let Some(dataset) = body.get("dataset").and_then(Value::as_str) {
        find(state, dataset)?.path
    } else {
        state.runs_dir()
    };
    std::fs::create_dir_all(&path)?;
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(&path).spawn()?;
    Ok(json!({ "opened": path }))
}

/// Read-only access to the files of an input folder through DuckDB views.
///
/// Every CSV or Parquet file becomes a view named after its path relative to
/// the folder, without extension and with `/` separators (for example
/// `asset-milestone` or `metadata/technology-assets`). Top-level files are also
/// available under the model's table name with underscores (`asset_milestone`).
pub struct InputData {
    connection: Connection,
    pub root: PathBuf,
    names: Vec<String>,
}

impl InputData {
    pub fn open(root: &Path) -> ApiResult<Self> {
        if !root.is_dir() {
            return Err(ApiError::bad_request(format!("input folder not found: {}", root.display())));
        }
        let connection = Connection::open_in_memory()?;
        let mut input = Self {
            connection,
            root: root.to_owned(),
            names: Vec::new(),
        };
        input.add_views(root, "", 0)?;
        Ok(input)
    }

    fn add_views(&mut self, folder: &Path, prefix: &str, depth: usize) -> ApiResult<()> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(folder)?
            .flatten()
            .map(|entry| entry.path())
            .collect();
        entries.sort();
        for path in entries {
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if path.is_dir() {
                if depth < 2 && !stem.starts_with('.') {
                    self.add_views(&path, &format!("{prefix}{stem}/"), depth + 1)?;
                }
                continue;
            }
            let reader = match path.extension().and_then(|extension| extension.to_str()) {
                Some("csv") => "read_csv_auto",
                Some("parquet") => "read_parquet",
                _ => continue,
            };
            let source = format!("{reader}({})", sql_string(&path.to_string_lossy()));
            let name = format!("{prefix}{stem}");
            let mut aliases = vec![name.clone()];
            if prefix.is_empty() && name.contains('-') {
                aliases.push(name.replace('-', "_"));
            }
            for alias in aliases {
                if self.names.contains(&alias) {
                    continue;
                }
                self.connection.execute_batch(&format!(
                    "CREATE VIEW {} AS SELECT * FROM {source}",
                    sql_ident(&alias)
                ))?;
                self.names.push(alias);
            }
        }
        Ok(())
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.iter().any(|candidate| candidate == name)
    }

    /// Quoted view name for use in SQL, or `None` when the file is missing.
    pub fn table(&self, name: &str) -> Option<String> {
        self.has(name).then(|| sql_ident(name))
    }

    pub fn columns(&self, name: &str) -> Vec<String> {
        crate::util::table_columns(&self.connection, name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(name)
    }

    #[test]
    fn reads_years_and_clusterability() {
        let tiny = summary(&fixture("Tiny"));
        assert_eq!(tiny.years, vec![2030]);
        assert!(!tiny.clusterable);
        assert!(summary(&fixture("Rolling Horizon")).clusterable);
        assert_eq!(summary(&fixture("Multi-year Investments")).years.len(), 2);
    }

    #[test]
    fn exposes_input_files_as_views() {
        let input = InputData::open(&fixture("Tiny")).unwrap();
        assert!(input.has("asset-milestone") && input.has("asset_milestone"));
        assert!(input.table("missing").is_none());
        let count: i64 = input
            .connection()
            .query_row("SELECT count(*) FROM \"asset\"", [], |row| row.get(0))
            .unwrap();
        assert!(count > 0);
    }
}
