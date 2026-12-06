//! Campaigns: one model run per sampled variant, executed by a background
//! runner thread with a bounded number of concurrent worker processes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use duckdb::Connection;
use serde_json::{json, Value};

use super::{open_input, sensitivity, validate, Row};
use crate::jobs;
use crate::state::AppState;
use crate::util::{now_seconds, sql_ident, sql_string, table_columns, ApiError, ApiResult};

const FILE: &str = "campaign.json";
const PHASES: [(&str, &str); 5] = [
    ("workers", "Making workers"),
    ("assign", "Assigning tasks"),
    ("generate", "Generating"),
    ("solve", "Solve"),
    ("write", "Export"),
];
const MAX_WORKERS: usize = 8;

/// Loaded campaigns, keyed by campaign folder.
static CAMPAIGNS: Mutex<BTreeMap<PathBuf, Arc<Mutex<Campaign>>>> = Mutex::new(BTreeMap::new());

pub(super) struct Campaign {
    id: String,
    dir: PathBuf,
    config: Value,
    status: String,
    error: Option<String>,
    parameters: Value,
    dimensions: Value,
    /// Every planned variant; `status` is pending, running, completed, failed or cancelled.
    variants: Vec<Value>,
    threads_per_worker: usize,
    /// Per worker: the variant index and job id it is running.
    slots: Vec<Option<(usize, String)>>,
    started_at: f64,
    finished_at: Option<f64>,
    runner: bool,
}

fn finished(variant: &Value) -> bool {
    matches!(variant["status"].as_str(), Some("completed" | "failed" | "cancelled"))
}

impl Campaign {
    fn to_json(&self, all_variants: bool) -> Value {
        let active: Vec<&str> = self.slots.iter().flatten().map(|(_, job)| job.as_str()).filter(|job| !job.is_empty()).collect();
        let processed: Vec<&Value> = self.variants.iter().filter(|variant| finished(variant)).collect();
        let solve = match self.status.as_str() {
            "queued" => 0,
            "completed" => PHASES.len(),
            _ => 3,
        };
        let phases: Vec<Value> = PHASES
            .iter()
            .enumerate()
            .map(|(index, (id, label))| {
                let status = match index.cmp(&solve) {
                    std::cmp::Ordering::Less => "done",
                    std::cmp::Ordering::Equal if self.status == "failed" => "failed",
                    std::cmp::Ordering::Equal => "active",
                    std::cmp::Ordering::Greater => "pending",
                };
                json!({ "id": id, "label": label, "status": status })
            })
            .collect();
        let workers: Vec<Value> = self
            .slots
            .iter()
            .enumerate()
            .map(|(index, slot)| match slot {
                Some((variant, _)) => json!({ "id": index + 1, "status": "running", "variant": variant + 1 }),
                None => json!({ "id": index + 1, "status": if self.status == "cancelled" { "cancelled" } else { "idle" }, "variant": null }),
            })
            .collect();
        json!({
            "id": self.id,
            "status": self.status,
            "current": processed.len(),
            "total": self.variants.len(),
            "activeJobId": active.first(),
            "activeJobIds": active,
            "nWorkers": self.slots.len(),
            "threadsPerWorker": self.threads_per_worker,
            "variants": if all_variants { json!(self.variants) } else { json!(processed) },
            "error": self.error,
            "config": self.config,
            "parameters": self.parameters,
            "dimensions": self.dimensions,
            "phases": phases,
            "workers": workers,
            "startedAt": self.started_at,
            "finishedAt": self.finished_at,
        })
    }

    /// Restore a campaign saved by an earlier session. Work in flight was lost
    /// with that session, so an unfinished campaign comes back paused.
    fn from_json(dir: PathBuf, value: Value) -> Self {
        let mut status = value["status"].as_str().unwrap_or("paused").to_owned();
        let mut error = value["error"].as_str().map(str::to_owned);
        if matches!(status.as_str(), "queued" | "running") {
            status = "paused".into();
            error = Some("Interrupted when the application closed; resume to continue.".into());
        }
        let mut variants = value["variants"].as_array().cloned().unwrap_or_default();
        for variant in variants.iter_mut().filter(|variant| !finished(variant)) {
            variant["status"] = json!("pending");
            variant["worker"] = Value::Null;
        }
        let count = |key: &str| value[key].as_u64().unwrap_or(1).max(1) as usize;
        Self {
            id: value["id"].as_str().unwrap_or_default().to_owned(),
            dir,
            config: value["config"].clone(),
            status,
            error,
            parameters: value["parameters"].clone(),
            dimensions: value["dimensions"].clone(),
            variants,
            threads_per_worker: count("threadsPerWorker"),
            slots: vec![None; count("nWorkers")],
            started_at: value["startedAt"].as_f64().unwrap_or_default(),
            finished_at: value["finishedAt"].as_f64(),
            runner: false,
        }
    }

    fn save(&self) -> ApiResult<()> {
        let temporary = self.dir.join(format!("{FILE}.tmp"));
        std::fs::write(&temporary, serde_json::to_vec_pretty(&self.to_json(true))?)?;
        std::fs::rename(temporary, self.dir.join(FILE))?;
        Ok(())
    }

    fn finish(&mut self, status: &str, error: Option<String>) {
        self.status = status.into();
        self.error = error.or(self.error.take());
        self.finished_at = Some(now_seconds());
    }

    fn active_jobs(&self) -> Vec<String> {
        self.slots.iter().flatten().map(|(_, job)| job.clone()).filter(|job| !job.is_empty()).collect()
    }
}

/// The parsed parameter rows of a campaign, with the input rows each one changes.
pub(super) struct Design {
    source: PathBuf,
    rows: Vec<Row>,
    conditions: Vec<String>,
}

impl Design {
    pub(super) fn new(state: &AppState, config: &Value) -> ApiResult<Self> {
        let validation = validate(state, config)?;
        if !validation.valid() {
            return Err(ApiError::bad_request(validation.errors.join("; ")));
        }
        let input = open_input(state, config["dataset"].as_str().unwrap_or_default())?;
        let conditions = validation.rows.iter().map(|row| row.condition(&input)).collect::<ApiResult<_>>()?;
        Ok(Self { source: input.root.clone(), rows: validation.rows, conditions })
    }

    /// The run configuration of one variant, with run-setting rows applied.
    pub(super) fn run_config(&self, config: &Value, values: &Value) -> Value {
        let mut config = config.clone();
        for row in self.rows.iter().filter(|row| row.entity_kind == "run") {
            let (key, default) = match row.column.as_str() {
                "representative_periods" => ("representativePeriods", 10.0),
                _ => ("extremePeriods", 5.0),
            };
            let value = values[&row.sample_group].as_f64().unwrap_or_default();
            let base = config[key].as_f64().unwrap_or(default);
            config[key] = json!((if row.operation == "multiply" { base * value } else { value }).round());
        }
        config
    }

    /// Copy the dataset to `folder` and apply the variant's parameter values to its CSV files.
    pub(super) fn prepare(&self, folder: &Path, values: &Value) -> ApiResult<()> {
        if folder.exists() {
            std::fs::remove_dir_all(folder)?;
        }
        copy_dir(&self.source, folder)?;
        let connection = Connection::open_in_memory()?;
        let mut files: Vec<&str> = self.rows.iter().map(|row| row.file.as_str()).filter(|file| !file.is_empty()).collect();
        files.sort_unstable();
        files.dedup();
        for file in files {
            let path = folder.join(file);
            if !path.is_file() {
                continue;
            }
            connection.execute_batch(&format!(
                "CREATE OR REPLACE TABLE variant AS SELECT * FROM read_csv_auto({})",
                sql_string(&path.to_string_lossy())
            ))?;
            let columns = table_columns(&connection, "variant");
            for (row, condition) in self.rows.iter().zip(&self.conditions).filter(|(row, _)| row.file == file) {
                if !columns.contains(&row.column) {
                    continue;
                }
                let value = values[&row.sample_group]
                    .as_f64()
                    .ok_or_else(|| ApiError::bad_request(format!("Missing sampled value for {}", row.sample_group)))?;
                let column = sql_ident(&row.column);
                let assigned = if row.operation == "multiply" { format!("{column} * ?") } else { "?".into() };
                let filter = if condition.is_empty() { String::new() } else { format!(" WHERE {condition}") };
                connection.execute(&format!("UPDATE variant SET {column} = {assigned}{filter}"), [value])?;
            }
            let temporary = path.with_extension("csv.tmp");
            connection.execute_batch(&format!("COPY variant TO {} (HEADER, DELIMITER ',')", sql_string(&temporary.to_string_lossy())))?;
            std::fs::rename(temporary, &path)?;
        }
        Ok(())
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn variant_name(index: usize) -> String {
    format!("variant-{:04}", index + 1)
}

fn campaign_handle(state: &AppState, id: &str) -> ApiResult<Arc<Mutex<Campaign>>> {
    if id.contains(['/', '\\']) {
        return Err(ApiError::not_found(format!("unknown campaign: {id}")));
    }
    let dir = state.run_dir(id)?;
    let mut campaigns = CAMPAIGNS.lock().unwrap();
    if let Some(campaign) = campaigns.get(&dir) {
        return Ok(campaign.clone());
    }
    let saved = std::fs::read(dir.join(FILE)).map_err(|_| ApiError::not_found(format!("unknown campaign: {id}")))?;
    let campaign = Arc::new(Mutex::new(Campaign::from_json(dir.clone(), serde_json::from_slice(&saved)?)));
    campaigns.insert(dir, campaign.clone());
    Ok(campaign)
}

pub fn create(state: &Arc<AppState>, config: Value) -> ApiResult {
    let validation = validate(state, &config)?;
    if !validation.valid() {
        return Err(ApiError::bad_request(validation.errors.join("; ")));
    }
    let samples = validation.sample()?;
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let requested = |key: &str, default: usize| config[key].as_f64().map_or(default, |value| value.max(1.0) as usize);
    let n_workers = requested("workers", 1).clamp(1, MAX_WORKERS.min(samples.len()).max(1));
    let threads = requested("threads", cpus).clamp(1, cpus);
    let prefix = jobs::safe_name(config["outputPrefix"].as_str().unwrap_or("campaign")).replace('/', "-");
    let stamp = (now_seconds() * 1000.0) as u64;
    let (id, dir) = (0..)
        .map(|attempt| if attempt == 0 { format!("{prefix}-{stamp}") } else { format!("{prefix}-{stamp}-{attempt}") })
        .map(|id| state.run_dir(&id).map(|dir| (id, dir)))
        .find(|candidate| candidate.as_ref().map_or(true, |(_, dir)| !dir.exists()))
        .expect("unbounded")?;
    let design = Design::new(state, &config)?;
    let variants: Vec<Value> = samples
        .iter()
        .enumerate()
        .map(|(index, values)| {
            let values: serde_json::Map<String, Value> = validation.keys.iter().cloned().zip(values.iter().map(|v| json!(v))).collect();
            let run = design.run_config(&config, &Value::Object(values.clone()));
            json!({
                "variant": index + 1,
                "parameterValues": values,
                "representativePeriods": if run["temporalMode"] == "clustered" { run["representativePeriods"].clone() } else { Value::Null },
                "outputId": format!("{id}/{}", variant_name(index)),
                "status": "pending",
                "objective": null,
                "terminationStatus": null,
                "worker": null,
                "error": null,
            })
        })
        .collect();
    // Check the run settings (solver, years, temporal mode) before anything is queued.
    let mut first = design.run_config(&config, &variants[0]["parameterValues"]);
    first["outputName"] = json!(variants[0]["outputId"]);
    jobs::RunConfig::from_json(state, &first)?;
    std::fs::create_dir_all(&dir)?;
    let campaign = Campaign {
        id,
        dir: dir.clone(),
        parameters: json!(validation.rows.iter().map(Row::to_json).collect::<Vec<_>>()),
        dimensions: json!(validation.dimensions()),
        config,
        status: "queued".into(),
        error: None,
        variants,
        threads_per_worker: (threads / n_workers).max(1),
        slots: vec![None; n_workers],
        started_at: now_seconds(),
        finished_at: None,
        runner: true,
    };
    campaign.save()?;
    let snapshot = campaign.to_json(false);
    let campaign = Arc::new(Mutex::new(campaign));
    CAMPAIGNS.lock().unwrap().insert(dir, campaign.clone());
    spawn_runner(state.clone(), campaign);
    Ok(json!({ "campaign": snapshot }))
}

pub fn snapshot(state: &AppState, id: &str) -> ApiResult {
    Ok(campaign_handle(state, id)?.lock().unwrap().to_json(false))
}

pub fn sensitivity(state: &AppState, id: &str) -> ApiResult {
    Ok(sensitivity::payload(&snapshot(state, id)?))
}

pub fn list(state: &AppState) -> ApiResult {
    let mut campaigns: Vec<Value> = std::fs::read_dir(state.runs_dir())
        .map(|entries| entries.flatten().filter(|entry| entry.path().join(FILE).is_file()).collect::<Vec<_>>())
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| snapshot(state, entry.file_name().to_str()?).ok())
        .map(|mut campaign| {
            if let Some(fields) = campaign.as_object_mut() {
                fields.remove("variants");
            }
            campaign
        })
        .collect();
    campaigns.sort_by(|a, b| b["startedAt"].as_f64().unwrap_or_default().total_cmp(&a["startedAt"].as_f64().unwrap_or_default()));
    Ok(json!({ "campaigns": campaigns }))
}

pub fn control(state: &Arc<AppState>, id: &str, action: &str) -> ApiResult {
    let handle = campaign_handle(state, id)?;
    let mut campaign = handle.lock().unwrap();
    match (action, campaign.status.as_str()) {
        ("pause", "running") => campaign.status = "paused".into(),
        ("pause", _) => return Err(ApiError::bad_request("Only a running campaign can be paused")),
        ("resume", "paused") => {
            campaign.status = "running".into();
            campaign.error = None;
            if !campaign.runner {
                campaign.runner = true;
                spawn_runner(state.clone(), handle.clone());
            }
        }
        ("resume", _) => return Err(ApiError::bad_request("Only a paused campaign can be resumed")),
        (_, "queued" | "running" | "paused") => {
            campaign.finish("cancelled", None);
            for job in campaign.active_jobs() {
                let _ = jobs::cancel(state, &job);
            }
        }
        _ => {}
    }
    campaign.save()?;
    Ok(campaign.to_json(false))
}

fn spawn_runner(state: Arc<AppState>, campaign: Arc<Mutex<Campaign>>) {
    std::thread::spawn(move || {
        let config = campaign.lock().unwrap().config.clone();
        match Design::new(&state, &config) {
            Ok(design) => run(&state, &campaign, &design),
            Err(error) => {
                let mut campaign = campaign.lock().unwrap();
                campaign.finish("failed", Some(error.message));
                campaign.runner = false;
                let _ = campaign.save();
            }
        }
    });
}

/// Record finished jobs; returns whether anything changed.
fn collect(state: &AppState, campaign: &mut Campaign) -> bool {
    let mut changed = false;
    for slot in 0..campaign.slots.len() {
        let Some((index, job_id)) = campaign.slots[slot].clone() else { continue };
        let job = state.jobs.lock().unwrap().get(&job_id).cloned();
        let (status, objective, termination, error) = match &job {
            Some(job) => {
                let job = job.lock().unwrap();
                if job.is_active() {
                    continue;
                }
                (job.status.clone(), job.objective, job.termination_status.clone(), job.error.clone())
            }
            None => ("failed".to_owned(), None, None, Some("the run job disappeared".to_owned())),
        };
        changed = true;
        campaign.slots[slot] = None;
        let number = index + 1;
        let variant = &mut campaign.variants[index];
        variant["worker"] = Value::Null;
        match status.as_str() {
            // A run stopped from the Runs view pauses the campaign; the variant is retried on resume.
            "cancelled" if campaign.status != "cancelled" => {
                variant["status"] = json!("pending");
                if campaign.status == "running" {
                    campaign.status = "paused".into();
                    campaign.error = Some(format!("Variant {number} was stopped; resume to continue."));
                }
            }
            _ => {
                variant["status"] = json!(status);
                variant["objective"] = json!(objective);
                variant["terminationStatus"] = json!(termination);
                variant["error"] = json!(error);
                if status == "failed" && campaign.status != "cancelled" {
                    let message = error.unwrap_or_else(|| "unknown error".into());
                    campaign.finish("failed", Some(format!("Variant {number} failed: {message}")));
                    for job in campaign.active_jobs() {
                        let _ = jobs::cancel(state, &job);
                    }
                }
            }
        }
    }
    changed
}

/// Prepare a variant's inputs and return its run configuration.
fn variant_run(design: &Design, config: &Value, threads: usize, dir: &Path, variant: &Value) -> ApiResult<Value> {
    let name = variant_name(variant["variant"].as_u64().unwrap_or(1) as usize - 1);
    let folder = dir.join("inputs").join(&name);
    design.prepare(&folder, &variant["parameterValues"])?;
    let mut run = design.run_config(config, &variant["parameterValues"]);
    run["dataset"] = json!(folder.to_string_lossy());
    run["outputName"] = variant["outputId"].clone();
    run["threads"] = json!(threads);
    Ok(run)
}

fn launch(state: &Arc<AppState>, design: &Design, config: &Value, threads: usize, dir: &Path, variant: &Value) -> ApiResult<String> {
    let run = variant_run(design, config, threads, dir, variant)?;
    let job = jobs::start(state, jobs::RunConfig::from_json(state, &run))?;
    Ok(job["id"].as_str().unwrap_or_default().to_owned())
}

fn run(state: &Arc<AppState>, handle: &Arc<Mutex<Campaign>>, design: &Design) {
    {
        let mut campaign = handle.lock().unwrap();
        if campaign.status == "queued" {
            campaign.status = "running".into();
        }
    }
    loop {
        let mut campaign = handle.lock().unwrap();
        let mut changed = collect(state, &mut campaign);
        while campaign.status == "running" {
            let Some(slot) = campaign.slots.iter().position(Option::is_none) else { break };
            let Some(index) = campaign.variants.iter().position(|variant| variant["status"] == "pending") else { break };
            campaign.variants[index]["status"] = json!("running");
            campaign.variants[index]["worker"] = json!(slot + 1);
            campaign.slots[slot] = Some((index, String::new()));
            let (variant, config, threads, dir) =
                (campaign.variants[index].clone(), campaign.config.clone(), campaign.threads_per_worker, campaign.dir.clone());
            drop(campaign);
            let started = launch(state, design, &config, threads, &dir, &variant);
            campaign = handle.lock().unwrap();
            changed = true;
            match started {
                Ok(job) => {
                    if campaign.status == "cancelled" {
                        let _ = jobs::cancel(state, &job);
                    }
                    campaign.slots[slot] = Some((index, job));
                }
                Err(error) => {
                    campaign.slots[slot] = None;
                    campaign.variants[index]["status"] = json!("failed");
                    campaign.variants[index]["worker"] = Value::Null;
                    campaign.variants[index]["error"] = json!(error.message);
                    if campaign.status != "cancelled" {
                        campaign.finish("failed", Some(format!("Variant {} failed: {}", index + 1, error.message)));
                        for job in campaign.active_jobs() {
                            let _ = jobs::cancel(state, &job);
                        }
                    }
                }
            }
        }
        let busy = campaign.slots.iter().any(Option::is_some);
        if campaign.status == "running" && !busy {
            campaign.finish("completed", None);
            changed = true;
        }
        if changed {
            let _ = campaign.save();
        }
        if campaign.status != "running" && !busy {
            campaign.runner = false;
            let _ = campaign.save();
            return;
        }
        drop(campaign);
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{tiny, tiny_config, Scratch};
    use super::*;

    fn read(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path).unwrap().lines().map(str::to_owned).collect()
    }

    #[test]
    fn prepares_variant_inputs() {
        let scratch = Scratch::new("variant");
        let design = Design::new(&scratch.state(), &tiny_config("lhs")).unwrap();
        let folder = scratch.0.join("inputs").join("variant-0001");
        design.prepare(&folder, &json!({ "wind capex": 1.5, "row_3": 0.02 })).unwrap();

        let original = read(&tiny().join("asset-commission.csv"));
        let changed = read(&folder.join("asset-commission.csv"));
        assert_eq!(changed[0], original[0]);
        assert_eq!(changed.len(), original.len());
        for (before, after) in original.iter().zip(&changed).skip(1) {
            let cost = |line: &str| line.split(',').nth(3).unwrap().parse::<f64>().unwrap();
            let factor = if before.starts_with("wind,") || before.starts_with("solar,") { 1.5 } else { 1.0 };
            assert_eq!(cost(after), cost(before) * factor, "{before} -> {after}");
            assert_eq!(after.split(',').next(), before.split(',').next());
        }
        let flows = read(&folder.join("flow-milestone.csv"));
        assert!(flows[1..].iter().all(|line| line.split(',').nth(4) == Some("0.02")), "{flows:?}");
        assert_eq!(read(&folder.join("asset.csv")), read(&tiny().join("asset.csv")));
    }

    #[test]
    fn variant_runs_land_inside_the_campaign() {
        let scratch = Scratch::new("variant-run");
        let state = scratch.state();
        let runs = scratch.0.join("runs");
        state.update_settings(|settings| settings.runs_dir = runs.clone()).unwrap();
        let config = tiny_config("lhs");
        let design = Design::new(&state, &config).unwrap();
        let campaign = runs.join("c-1");
        let variant = json!({ "variant": 2, "outputId": "c-1/variant-0002", "parameterValues": { "wind capex": 1.0, "row_3": 0.01 } });
        let run = jobs::RunConfig::from_json(&state, &variant_run(&design, &config, 2, &campaign, &variant).unwrap()).unwrap();
        assert_eq!(run.input_dir, campaign.join("inputs").join("variant-0002"));
        assert_eq!(run.output_dir, campaign.join("variant-0002"));
        assert_eq!(run.solver, "highs");
        assert!(run.input_dir.join("flow-milestone.csv").is_file());
    }

    #[test]
    fn restores_interrupted_campaigns_paused() {
        let saved = json!({
            "id": "c-1", "status": "running", "nWorkers": 2, "threadsPerWorker": 3, "total": 2,
            "variants": [
                { "variant": 1, "status": "completed", "objective": 4.0, "parameterValues": { "a": 1.0 } },
                { "variant": 2, "status": "running", "worker": 1, "parameterValues": { "a": 2.0 } },
            ],
        });
        let campaign = Campaign::from_json(PathBuf::from("c-1"), saved);
        let snapshot = campaign.to_json(false);
        assert_eq!(snapshot["status"], "paused");
        assert_eq!(snapshot["current"], 1);
        assert_eq!(snapshot["variants"].as_array().unwrap().len(), 1);
        assert_eq!(campaign.variants[1]["status"], "pending");
        assert_eq!(snapshot["workers"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot["phases"][3]["status"], "active");
    }
}
