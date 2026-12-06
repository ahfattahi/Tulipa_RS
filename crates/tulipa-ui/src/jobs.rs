//! Run jobs. Each run executes in a worker process (this executable started
//! with `--run-job`), so a run can be stopped at any time and a solver crash
//! cannot take the window down.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use crate::api::Request;
use crate::datasets;
use crate::solvers;
use crate::state::{open_read_only, AppState};
use crate::util::{first_row, now_seconds, table_exists, ApiError, ApiResult};

const LOG_LIMIT: usize = 5000;
const LOG_TAIL: usize = 400;

/// Validated run settings, also written to `run-config.json` for the worker.
#[derive(Clone, Debug)]
pub struct RunConfig {
    pub dataset_id: String,
    pub dataset_name: String,
    pub input_dir: PathBuf,
    pub output_name: String,
    pub output_dir: PathBuf,
    pub temporal_mode: String,
    pub years: Vec<i64>,
    pub representative_periods: usize,
    pub period_duration: usize,
    pub clustering_method: String,
    pub clustering_distance: String,
    pub clustering_weight_type: String,
    pub clustering_seed: u64,
    pub extreme_periods: usize,
    pub threads: usize,
    pub solver: String,
    pub solve_method: String,
    pub time_limit: f64,
    pub feasibility_tol: f64,
    pub optimality_tol: f64,
    pub bar_conv_tol: f64,
    pub numeric_focus: i64,
    pub presolve: i64,
    pub scale_flag: i64,
    pub agg_fill: i64,
    pub bar_homogeneous: i64,
    pub dual_reductions: i64,
    pub compute_duals: bool,
    pub export_csv: bool,
    /// The request as sent, kept for the job snapshot and run summary.
    pub raw: Value,
}

fn text<'a>(config: &'a Value, key: &str, default: &'a str) -> &'a str {
    config.get(key).and_then(Value::as_str).filter(|value| !value.is_empty()).unwrap_or(default)
}

fn number(config: &Value, key: &str, default: f64) -> f64 {
    config
        .get(key)
        .and_then(|value| value.as_f64().or_else(|| value.as_str()?.parse().ok()))
        .unwrap_or(default)
}

fn boolean(config: &Value, key: &str, default: bool) -> bool {
    config.get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// Sanitize an output name; `/` separates sub-folders (e.g. campaign variants).
pub fn safe_name(value: &str) -> String {
    let segments: Vec<String> = value
        .split(['/', '\\'])
        .map(|segment| {
            let cleaned: String = segment
                .trim()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' })
                .collect();
            cleaned.trim_matches(|c| c == '.' || c == '-').to_owned()
        })
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() { "tulipa-run".into() } else { segments.join("/") }
}

impl RunConfig {
    pub fn from_json(state: &AppState, config: &Value) -> ApiResult<Self> {
        let dataset = datasets::find(state, text(config, "dataset", ""))?;
        datasets::validate_folder(&dataset.path)?;
        let summary = datasets::summary(&dataset.path);
        if let Some(error) = summary.error {
            return Err(ApiError::bad_request(format!("could not read {}: {error}", dataset.name)));
        }
        let mut years: Vec<i64> = config
            .get("years")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        years.sort_unstable();
        years.dedup();
        if let Some(missing) = years.iter().find(|year| !summary.years.contains(year)) {
            return Err(ApiError::bad_request(format!("{} has no milestone year {missing}", dataset.name)));
        }
        if years.is_empty() {
            years = summary.years.clone();
        }
        let temporal_mode = text(config, "temporalMode", "input").to_owned();
        if !matches!(temporal_mode.as_str(), "input" | "clustered" | "full_hourly") {
            return Err(ApiError::bad_request(format!("unknown temporal mode: {temporal_mode}")));
        }
        if temporal_mode != "input" && !summary.clusterable {
            return Err(ApiError::bad_request(format!(
                "{} has no chronological profiles; choose input-defined periods",
                dataset.name
            )));
        }
        let representative_periods = number(config, "representativePeriods", 10.0).clamp(1.0, 365.0) as usize;
        let extreme_periods = number(config, "extremePeriods", 0.0).clamp(0.0, 5.0) as usize;
        if temporal_mode == "clustered" && extreme_periods >= representative_periods {
            return Err(ApiError::bad_request("extreme periods must be fewer than representative periods"));
        }
        let clustering_method = text(config, "clusteringMethod", "k_medoids").to_owned();
        if !matches!(clustering_method.as_str(), "k_medoids" | "k_means" | "convex_hull" | "convex_hull_with_null" | "conical_hull") {
            return Err(ApiError::bad_request(format!("unknown clustering method: {clustering_method}")));
        }
        let clustering_distance = text(config, "clusteringDistance", "euclidean").to_owned();
        if !matches!(clustering_distance.as_str(), "euclidean" | "cosine") {
            return Err(ApiError::bad_request(format!("unknown distance: {clustering_distance}")));
        }
        let solver = text(config, "solver", "highs").to_owned();
        let detected = solvers::detected().iter().find(|info| info.id == solver);
        match detected {
            None => return Err(ApiError::bad_request(format!("unknown solver: {solver}"))),
            Some(info) if !info.available => {
                return Err(ApiError::bad_request(format!(
                    "{} is not available: {}",
                    info.name,
                    info.reason.clone().unwrap_or_default()
                )))
            }
            _ => {}
        }
        let solve_method = text(config, "solveMethod", "automatic").to_owned();
        if !solvers::method_ids(&solver).contains(&solve_method.as_str()) {
            return Err(ApiError::bad_request(format!("{solver} has no method {solve_method}")));
        }
        let cpu_threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let output_name = safe_name(text(config, "outputName", "tulipa-run"));
        let output_dir = state.run_dir(&output_name)?;
        Ok(Self {
            dataset_id: dataset.id.clone(),
            dataset_name: dataset.name.clone(),
            input_dir: dataset.path.clone(),
            output_name,
            output_dir,
            temporal_mode,
            years,
            representative_periods,
            period_duration: number(config, "periodDuration", 24.0).clamp(1.0, 8760.0) as usize,
            clustering_method,
            clustering_distance,
            clustering_weight_type: text(config, "clusteringWeightType", "dirac").to_owned(),
            clustering_seed: number(config, "clusteringSeed", 20260821.0).max(0.0) as u64,
            extreme_periods,
            threads: (number(config, "threads", cpu_threads as f64) as usize).clamp(1, cpu_threads),
            solver,
            solve_method,
            time_limit: number(config, "timeLimit", 0.0).max(0.0),
            feasibility_tol: number(config, "feasibilityTol", 1e-7),
            optimality_tol: number(config, "optimalityTol", 1e-7),
            bar_conv_tol: number(config, "barConvTol", 1e-8),
            numeric_focus: number(config, "numericFocus", 0.0) as i64,
            presolve: number(config, "presolve", -1.0) as i64,
            scale_flag: number(config, "scaleFlag", -1.0) as i64,
            agg_fill: number(config, "aggFill", -1.0) as i64,
            bar_homogeneous: number(config, "barHomogeneous", -1.0) as i64,
            dual_reductions: number(config, "dualReductions", -1.0) as i64,
            compute_duals: boolean(config, "computeDuals", true),
            export_csv: boolean(config, "exportCsv", false),
            raw: config.clone(),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "datasetId": self.dataset_id,
            "datasetName": self.dataset_name,
            "inputDir": self.input_dir,
            "outputName": self.output_name,
            "outputDir": self.output_dir,
            "temporalMode": self.temporal_mode,
            "years": self.years,
            "representativePeriods": self.representative_periods,
            "periodDuration": self.period_duration,
            "clusteringMethod": self.clustering_method,
            "clusteringDistance": self.clustering_distance,
            "clusteringWeightType": self.clustering_weight_type,
            "clusteringSeed": self.clustering_seed,
            "extremePeriods": self.extreme_periods,
            "threads": self.threads,
            "solver": self.solver,
            "solveMethod": self.solve_method,
            "timeLimit": self.time_limit,
            "feasibilityTol": self.feasibility_tol,
            "optimalityTol": self.optimality_tol,
            "barConvTol": self.bar_conv_tol,
            "numericFocus": self.numeric_focus,
            "presolve": self.presolve,
            "scaleFlag": self.scale_flag,
            "aggFill": self.agg_fill,
            "barHomogeneous": self.bar_homogeneous,
            "dualReductions": self.dual_reductions,
            "computeDuals": self.compute_duals,
            "exportCsv": self.export_csv,
            "raw": self.raw,
        })
    }

    /// Read a configuration written by `to_json` (in the worker process).
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let value: Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let s = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let f = |key: &str| value.get(key).and_then(Value::as_f64).unwrap_or_default();
        let i = |key: &str| value.get(key).and_then(Value::as_i64).unwrap_or_default();
        let b = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or_default();
        Ok(Self {
            dataset_id: s("datasetId"),
            dataset_name: s("datasetName"),
            input_dir: PathBuf::from(s("inputDir")),
            output_name: s("outputName"),
            output_dir: PathBuf::from(s("outputDir")),
            temporal_mode: s("temporalMode"),
            years: value
                .get("years")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default(),
            representative_periods: i("representativePeriods") as usize,
            period_duration: i("periodDuration") as usize,
            clustering_method: s("clusteringMethod"),
            clustering_distance: s("clusteringDistance"),
            clustering_weight_type: s("clusteringWeightType"),
            clustering_seed: i("clusteringSeed") as u64,
            extreme_periods: i("extremePeriods") as usize,
            threads: (i("threads") as usize).max(1),
            solver: s("solver"),
            solve_method: s("solveMethod"),
            time_limit: f("timeLimit"),
            feasibility_tol: f("feasibilityTol"),
            optimality_tol: f("optimalityTol"),
            bar_conv_tol: f("barConvTol"),
            numeric_focus: i("numericFocus"),
            presolve: i("presolve"),
            scale_flag: i("scaleFlag"),
            agg_fill: i("aggFill"),
            bar_homogeneous: i("barHomogeneous"),
            dual_reductions: i("dualReductions"),
            compute_duals: b("computeDuals"),
            export_csv: b("exportCsv"),
            raw: value.get("raw").cloned().unwrap_or(Value::Null),
        })
    }
}

pub struct Job {
    pub id: String,
    pub status: String,
    pub dataset: String,
    pub output_id: String,
    pub output_dir: PathBuf,
    pub started_at: f64,
    pub finished_at: Option<f64>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub termination_status: Option<String>,
    pub objective: Option<f64>,
    pub config: Value,
    pub log: Vec<String>,
    child: Option<Child>,
    cancelled: bool,
}

impl Job {
    fn stage(&self) -> String {
        self.log
            .iter()
            .rev()
            .find_map(|line| line.strip_prefix("PHASE START ").map(|stage| stage.trim().to_owned()))
            .unwrap_or_else(|| "queued".into())
    }

    fn push(&mut self, line: String) {
        if self.error.is_none() {
            if let Some(message) = line.strip_prefix("ERROR:") {
                self.error = Some(message.trim().to_owned());
            }
        }
        self.log.push(line);
        if self.log.len() > LOG_LIMIT {
            self.log.drain(..self.log.len() - LOG_LIMIT);
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.status.as_str(), "queued" | "running")
    }

    pub fn snapshot(&self) -> Value {
        let tail = &self.log[self.log.len().saturating_sub(LOG_TAIL)..];
        json!({
            "id": self.id,
            "status": self.status,
            "stage": if self.status == "completed" { "complete".to_owned() } else { self.stage() },
            "dataset": self.dataset,
            "outputId": self.output_id,
            "outputDir": self.output_dir,
            "startedAt": self.started_at,
            "finishedAt": self.finished_at,
            "exitCode": self.exit_code,
            "error": self.error,
            "terminationStatus": self.termination_status,
            "objective": self.objective,
            "config": self.config,
            "log": tail,
        })
    }
}

fn job_handle(state: &AppState, id: &str) -> ApiResult<Arc<Mutex<Job>>> {
    state
        .jobs
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("unknown job: {id}")))
}

pub fn snapshot(state: &AppState, id: &str) -> ApiResult {
    Ok(job_handle(state, id)?.lock().unwrap().snapshot())
}

pub fn cancel(state: &AppState, id: &str) -> ApiResult {
    let handle = job_handle(state, id)?;
    let mut job = handle.lock().unwrap();
    if job.is_active() {
        job.cancelled = true;
        if let Some(child) = job.child.as_mut() {
            let _ = child.kill();
        }
        job.push("Run stopped by user.".into());
    }
    Ok(job.snapshot())
}

fn worker_command(config_path: &Path) -> std::io::Result<Command> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command
        .arg("--run-job")
        .arg(config_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command)
}

/// Start a run and return its job snapshot.
pub fn start(state: &Arc<AppState>, config: ApiResult<RunConfig>) -> ApiResult {
    let config = config?;
    let busy = state.jobs.lock().unwrap().values().any(|job| {
        let job = job.lock().unwrap();
        job.is_active() && job.output_dir == config.output_dir
    });
    if busy {
        return Err(ApiError::bad_request(format!(
            "another run is writing to {}; choose a different output name",
            config.output_name
        )));
    }
    std::fs::create_dir_all(&config.output_dir)?;
    for stale in ["results.duckdb", "results.duckdb.wal", "solver.log"] {
        let path = config.output_dir.join(stale);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|error| {
                ApiError::bad_request(format!("could not replace {}: {error}", path.display()))
            })?;
        }
    }
    let config_path = config.output_dir.join("run-config.json");
    std::fs::write(&config_path, serde_json::to_vec_pretty(&config.to_json())?)?;

    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let id = format!("job-{}", COUNTER.fetch_add(1, Ordering::Relaxed));
    let mut child = worker_command(&config_path)?.spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let job = Arc::new(Mutex::new(Job {
        id: id.clone(),
        status: "running".into(),
        dataset: config.dataset_name.clone(),
        output_id: config.output_name.clone(),
        output_dir: config.output_dir.clone(),
        started_at: now_seconds(),
        finished_at: None,
        exit_code: None,
        error: None,
        termination_status: None,
        objective: None,
        config: config.raw.clone(),
        log: vec![format!("Starting {} on {}", config.output_name, config.dataset_name)],
        child: Some(child),
        cancelled: false,
    }));
    state.jobs.lock().unwrap().insert(id, job.clone());

    let readers: Vec<_> = [stdout.map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                           stderr.map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)]
        .into_iter()
        .flatten()
        .map(|stream| {
            let job = job.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    job.lock().unwrap().push(line);
                }
            })
        })
        .collect();

    let snapshot = job.lock().unwrap().snapshot();
    std::thread::spawn(move || {
        for reader in readers {
            let _ = reader.join();
        }
        finish(&job);
    });
    Ok(snapshot)
}

fn finish(job: &Arc<Mutex<Job>>) {
    let mut child = job.lock().unwrap().child.take();
    let code = child.as_mut().and_then(|child| child.wait().ok()).and_then(|status| status.code());
    let mut job = job.lock().unwrap();
    job.exit_code = code;
    job.finished_at = Some(now_seconds());
    let database = job.output_dir.join("results.duckdb");
    if job.cancelled {
        job.status = "cancelled".into();
        return;
    }
    if code == Some(0) && database.is_file() {
        if let Ok(connection) = open_read_only(&database) {
            if let Ok(summary) = first_row(&connection, "SELECT termination_status, objective FROM run_summary") {
                job.termination_status = summary.get("termination_status").and_then(Value::as_str).map(str::to_owned);
                job.objective = summary.get("objective").and_then(Value::as_f64);
            }
        }
        job.status = "completed".into();
        job.push("PHASE START complete".into());
    } else {
        job.status = "failed".into();
        if job.error.is_none() {
            job.error = Some(format!("the run stopped unexpectedly (exit code {})", code.map_or("unknown".into(), |c| c.to_string())));
        }
    }
}

fn run_ids(root: &Path, relative: &str, depth: usize, output: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let id = if relative.is_empty() { name.clone() } else { format!("{relative}/{name}") };
        if path.join("results.duckdb").is_file() {
            output.push(id);
        } else if depth < 2 {
            run_ids(&path, &id, depth + 1, output);
        }
    }
}

fn describe_run(state: &AppState, id: &str) -> Option<Value> {
    let database = state.run_database(id).ok()?;
    let modified = std::fs::metadata(&database)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64());
    let connection = open_read_only(&database).ok()?;
    let summary = if table_exists(&connection, "run_summary") {
        first_row(&connection, "SELECT * FROM run_summary").ok()?
    } else {
        Value::Object(Map::new())
    };
    let years: Vec<i64> = summary
        .get("solve_years")
        .and_then(Value::as_str)
        .map(|years| years.split(',').filter_map(|year| year.trim().parse().ok()).collect())
        .unwrap_or_default();
    Some(json!({
        "id": id,
        "name": id,
        "years": years,
        "repDays": summary.get("n_repDays"),
        "status": summary.get("termination_status").cloned().unwrap_or(json!("unknown")),
        "multiYear": years.len() > 1,
        "modifiedAt": modified,
        "dataset": summary.get("scenario"),
        "solver": summary.get("solver"),
        "objective": summary.get("objective"),
    }))
}

pub fn runs_index(state: &AppState) -> ApiResult {
    let mut ids = Vec::new();
    run_ids(&state.runs_dir(), "", 0, &mut ids);
    let active: Vec<PathBuf> = state
        .jobs
        .lock()
        .unwrap()
        .values()
        .filter_map(|job| {
            let job = job.lock().unwrap();
            job.is_active().then(|| job.output_dir.clone())
        })
        .collect();
    let mut runs: Vec<Value> = ids
        .iter()
        .filter(|id| state.run_dir(id).map_or(true, |dir| !active.contains(&dir)))
        .filter_map(|id| describe_run(state, id))
        .collect();
    runs.sort_by(|a, b| {
        b["modifiedAt"].as_f64().unwrap_or(0.0).total_cmp(&a["modifiedAt"].as_f64().unwrap_or(0.0))
    });
    Ok(json!({
        "runs": runs,
        "version": env!("CARGO_PKG_VERSION"),
        "runsDir": state.runs_dir(),
    }))
}

pub fn delete_run(state: &AppState, request: &Request) -> ApiResult {
    let id = request.required("run")?;
    let dir = state.run_dir(id)?;
    let busy = state.jobs.lock().unwrap().values().any(|job| {
        let job = job.lock().unwrap();
        job.is_active() && job.output_dir == dir
    });
    if busy {
        return Err(ApiError::bad_request("stop the run before deleting it"));
    }
    if !dir.join("results.duckdb").is_file() {
        return Err(ApiError::not_found(format!("run not found: {id}")));
    }
    std::fs::remove_dir_all(&dir)?;
    let mut index = runs_index(state)?;
    index["deleted"] = json!(id);
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_output_names() {
        assert_eq!(safe_name("my run 2050"), "my-run-2050");
        assert_eq!(safe_name("campaign/variant 1"), "campaign/variant-1");
        assert_eq!(safe_name("../.."), "tulipa-run");
    }

    #[test]
    fn stage_comes_from_last_phase_line() {
        let mut job = Job {
            id: "job-1".into(),
            status: "running".into(),
            dataset: String::new(),
            output_id: String::new(),
            output_dir: PathBuf::new(),
            started_at: 0.0,
            finished_at: None,
            exit_code: None,
            error: None,
            termination_status: None,
            objective: None,
            config: Value::Null,
            log: Vec::new(),
            child: None,
            cancelled: false,
        };
        assert_eq!(job.stage(), "queued");
        job.push("PHASE START load_csv".into());
        job.push("ERROR: broken input".into());
        job.push("PHASE START solve_model".into());
        assert_eq!(job.stage(), "solve_model");
        assert_eq!(job.error.as_deref(), Some("broken input"));
    }
}
