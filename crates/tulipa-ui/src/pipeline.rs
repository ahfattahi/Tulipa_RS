//! The run worker: `tulipa-ui --run-job <run-config.json>`. Progress goes to
//! stdout as plain lines; `PHASE START <stage>` lines drive the progress view
//! and an `ERROR:` line carries the message shown to the user.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use duckdb::{params, Connection};
use tulipa_energy_model::create_model::{compile_model_with_options, CompileOptions};
use tulipa_energy_model::io::{export_solution_to_csv_files, read_csv_folder_inferred};
use tulipa_energy_model::solve_model::{fixed_integer_duals, save_solution, TerminationStatus};

use crate::jobs::RunConfig;
use crate::solvers;
use crate::temporal::{self, ClusterSettings};

type Failure = Box<dyn std::error::Error>;

fn say(line: impl AsRef<str>) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{}", line.as_ref());
    let _ = stdout.flush();
}

fn phase(stage: &str, message: &str) {
    say(format!("PHASE START {stage}"));
    say(message);
}

pub fn worker_main(config_path: &Path) -> i32 {
    let config = match RunConfig::from_file(config_path) {
        Ok(config) => config,
        Err(error) => {
            say(format!("ERROR: could not read the run configuration: {error}"));
            return 2;
        }
    };
    match run(&config) {
        Ok(()) => 0,
        Err(error) => {
            say(format!("ERROR: {error}"));
            1
        }
    }
}

/// Copy new solver log lines to stdout while the solver runs.
struct LogTail {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<String>>,
}

impl LogTail {
    fn start(path: PathBuf) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut offset = 0u64;
            let mut text = String::new();
            let mut pending = String::new();
            loop {
                let done = flag.load(Ordering::Relaxed);
                if let Ok(mut file) = std::fs::File::open(&path) {
                    if file.seek(SeekFrom::Start(offset)).is_ok() {
                        let mut bytes = Vec::new();
                        if let Ok(read) = file.read_to_end(&mut bytes) {
                            offset += read as u64;
                            let chunk = String::from_utf8_lossy(&bytes);
                            text.push_str(&chunk);
                            pending.push_str(&chunk);
                            while let Some(end) = pending.find('\n') {
                                say(pending[..end].trim_end_matches('\r'));
                                pending.drain(..=end);
                            }
                        }
                    }
                }
                if done {
                    if !pending.is_empty() {
                        say(&pending);
                    }
                    return text;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        Self { stop, thread: Some(thread) }
    }

    fn finish(mut self) -> String {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().and_then(|thread| thread.join().ok()).unwrap_or_default()
    }
}

fn status_name(status: &TerminationStatus) -> String {
    match status {
        TerminationStatus::Optimal => "OPTIMAL".into(),
        TerminationStatus::Infeasible => "INFEASIBLE".into(),
        TerminationStatus::Unbounded => "DUAL_INFEASIBLE".into(),
        TerminationStatus::InfeasibleOrUnbounded => "INFEASIBLE_OR_UNBOUNDED".into(),
        TerminationStatus::Limit => "TIME_LIMIT".into(),
        TerminationStatus::Other(other) => other.to_uppercase(),
    }
}

fn run(config: &RunConfig) -> Result<(), Failure> {
    let total = Instant::now();
    let mut seconds: BTreeMap<&str, f64> = BTreeMap::new();
    std::fs::create_dir_all(&config.output_dir)?;
    let connection = Connection::open_in_memory()?;
    connection.execute_batch(&format!("SET threads = {}", config.threads))?;

    phase("load_csv", &format!("Loading input data from {}", config.input_dir.display()));
    let start = Instant::now();
    read_csv_folder_inferred(&connection, &config.input_dir)?;
    seconds.insert("load_sec", start.elapsed().as_secs_f64());

    phase("filter_milestone_years", &format!("Selecting milestone years {:?}", config.years));
    let start = Instant::now();
    temporal::filter_years(&connection, &config.years)?;
    seconds.insert("filter_years_sec", start.elapsed().as_secs_f64());

    let start = Instant::now();
    match config.temporal_mode.as_str() {
        "clustered" => {
            phase(
                "cluster_profiles",
                &format!(
                    "Clustering profiles into {} representative periods of {} hours ({}, {})",
                    config.representative_periods,
                    config.period_duration,
                    config.clustering_method,
                    config.clustering_distance
                ),
            );
            let settings = ClusterSettings {
                period_duration: config.period_duration,
                representative_periods: config.representative_periods,
                method: config.clustering_method.clone(),
                distance: config.clustering_distance.clone(),
                weight_type: config.clustering_weight_type.clone(),
                seed: config.clustering_seed,
                extreme_periods: config.extreme_periods,
            };
            temporal::cluster(&connection, &settings, &mut |line| say(line))?;
        }
        "full_hourly" => {
            phase("cluster_profiles", "Preparing one full-resolution period per year");
            say(temporal::full_hourly(&connection)?);
        }
        _ => say("Using the representative periods defined in the input"),
    }
    seconds.insert("cluster_sec", start.elapsed().as_secs_f64());

    phase("create_tulipa_model", "Validating input and building the optimisation model");
    let start = Instant::now();
    let options = CompileOptions { threads: config.threads, ..CompileOptions::default() };
    let (compiled, timings) = compile_model_with_options(&connection, &options)?;
    seconds.insert("problem_build_sec", start.elapsed().as_secs_f64());
    for (key, name) in [
        ("defaults", "populate_defaults_sec"),
        ("variables", "create_problem_sec"),
        ("constraints", "create_model_sec"),
    ] {
        if let Some(value) = timings.get(key) {
            seconds.insert(name, *value);
        }
    }
    say(format!(
        "Model: {} variables, {} constraints, {} nonzeros",
        compiled.model.variables.len(),
        compiled.model.constraints.len(),
        compiled.model.values.len()
    ));

    let solver_name = solvers::detected()
        .iter()
        .find(|info| info.id == config.solver)
        .map_or(config.solver.clone(), |info| match &info.version {
            Some(version) => format!("{} {version}", info.name),
            None => info.name.to_owned(),
        });
    phase("solve_model", &format!("Solving with {solver_name} ({})", config.solve_method));
    let log_path = config.output_dir.join("solver.log");
    let _ = std::fs::remove_file(&log_path);
    let parameters = solvers::parameters(config, &log_path);
    let solver = solvers::make(&config.solver, parameters.clone())?;
    let tail = solvers::writes_log_file(&config.solver).then(|| LogTail::start(log_path.clone()));
    let start = Instant::now();
    let solved = solver.solve(&compiled.model);
    let solver_log = tail.map(LogTail::finish).unwrap_or_default();
    let mut result = solved?;
    seconds.insert("solve_sec", start.elapsed().as_secs_f64());
    let status = status_name(&result.status);
    say(format!("Solver finished: {status} ({})", result.solver_status));

    phase("save_solution", "Saving results");
    let start = Instant::now();
    if let Some(solution) = result.solution.as_mut() {
        say(format!("Objective value: {}", solution.objective));
        if config.compute_duals && solution.dual_rows.is_none() {
            say("Computing duals with integer variables fixed");
            let (columns, rows) = fixed_integer_duals(solver.as_ref(), &compiled.model, solution)?;
            solution.dual_columns = Some(columns);
            solution.dual_rows = Some(rows);
        }
        save_solution(&connection, &compiled, solution, config.compute_duals)?;
        if config.export_csv {
            let folder = config.output_dir.join("csv");
            std::fs::create_dir_all(&folder)?;
            export_solution_to_csv_files(&connection, &folder)?;
            say(format!("Exported CSV results to {}", folder.display()));
        }
    } else {
        say(format!("No feasible solution ({status}); the model was saved without results."));
    }
    seconds.insert("save_sec", start.elapsed().as_secs_f64());
    seconds.insert("total_sec", total.elapsed().as_secs_f64());

    let summary = Summary {
        solver_name: &solver_name,
        status: &status,
        primal: if result.solution.is_some() { "FEASIBLE_POINT" } else { "NO_SOLUTION" },
        objective: result.solution.as_ref().map(|s| s.objective),
        variables: compiled.model.variables.len(),
        constraints: compiled.model.constraints.len(),
    };
    write_database(&connection, config, &summary, &seconds, &parameters, &solver_log)?;
    say(format!("Results saved to {}", config.output_dir.join("results.duckdb").display()));
    Ok(())
}

struct Summary<'a> {
    solver_name: &'a str,
    status: &'a str,
    primal: &'a str,
    objective: Option<f64>,
    variables: usize,
    constraints: usize,
}

fn write_database(
    connection: &Connection,
    config: &RunConfig,
    summary: &Summary,
    seconds: &BTreeMap<&str, f64>,
    parameters: &toml::Table,
    solver_log: &str,
) -> Result<(), Failure> {
    let years = config.years.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let rep_periods: Option<i64> = connection
        .query_row(
            "SELECT max(n) FROM (SELECT count(*) AS n FROM rep_periods_data GROUP BY milestone_year)",
            [],
            |row| row.get(0),
        )
        .ok()
        .flatten();
    let clustered = config.temporal_mode == "clustered";
    connection.execute_batch(
        "CREATE OR REPLACE TABLE run_summary (
             engine VARCHAR, solver VARCHAR, scenario VARCHAR, input_dir VARCHAR, mode VARCHAR,
             solve_years VARCHAR, n_repDays BIGINT, period_duration BIGINT,
             clustering_method VARCHAR, clustering_distance VARCHAR, clustering_weight_type VARCHAR,
             clustering_seed BIGINT, extreme_periods BIGINT, threads BIGINT, objective DOUBLE,
             termination_status VARCHAR, primal_status VARCHAR, model_variables BIGINT,
             model_structural_constraints BIGINT, created_at TIMESTAMP)",
    )?;
    connection.execute(
        "INSERT INTO run_summary VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, current_timestamp)",
        params![
            format!("Tulipa Energy Model (Rust) {}", env!("CARGO_PKG_VERSION")),
            summary.solver_name,
            config.dataset_name,
            config.input_dir.display().to_string(),
            config.temporal_mode,
            years,
            rep_periods,
            if clustered { Some(config.period_duration as i64) } else { None },
            clustered.then(|| config.clustering_method.clone()),
            clustered.then(|| config.clustering_distance.clone()),
            clustered.then(|| config.clustering_weight_type.clone()),
            if clustered { Some(config.clustering_seed as i64) } else { None },
            if clustered { Some(config.extreme_periods as i64) } else { None },
            config.threads as i64,
            summary.objective,
            summary.status,
            summary.primal,
            summary.variables as i64,
            summary.constraints as i64,
        ],
    )?;

    let names: Vec<&str> = seconds.keys().copied().collect();
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TABLE timing_summary ({})",
        names.iter().map(|name| format!("{name} DOUBLE")).collect::<Vec<_>>().join(", ")
    ))?;
    let values = names.iter().map(|name| seconds[name].to_string()).collect::<Vec<_>>().join(", ");
    connection.execute_batch(&format!("INSERT INTO timing_summary VALUES ({values})"))?;

    connection.execute_batch("CREATE OR REPLACE TABLE solver_settings (attribute VARCHAR, value VARCHAR)")?;
    for (key, value) in parameters {
        let text = match value {
            toml::Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        connection.execute("INSERT INTO solver_settings VALUES (?, ?)", params![key, text])?;
    }
    connection.execute_batch(
        "CREATE OR REPLACE TABLE gurobi_log (solver VARCHAR, log_text VARCHAR, created_at TIMESTAMP)",
    )?;
    connection.execute(
        "INSERT INTO gurobi_log VALUES (?, ?, current_timestamp)",
        params![config.solver, solver_log],
    )?;

    let path = config.output_dir.join("results.duckdb");
    let partial = config.output_dir.join("results.partial.duckdb");
    let _ = std::fs::remove_file(&partial);
    let attached = crate::util::sql_string(&partial.display().to_string());
    connection.execute_batch(&format!(
        "ATTACH {attached} AS results_out; COPY FROM DATABASE memory TO results_out; DETACH results_out;"
    ))?;
    std::fs::rename(&partial, &path)?;
    Ok(())
}
