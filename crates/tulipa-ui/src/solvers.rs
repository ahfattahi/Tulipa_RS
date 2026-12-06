//! Solver discovery and translation of UI settings to solver parameters.
//!
//! HiGHS is compiled in. Gurobi, CPLEX and Xpress are found and loaded at run
//! time, so the same executable works whether or not they are installed.

use std::path::Path;
use std::sync::OnceLock;

use serde_json::{json, Value};
use tulipa_energy_model::solve_model::{cplex, gurobi, highs, xpress, Solver};
use toml::{Table, Value as Toml};

use crate::jobs::RunConfig;

pub struct SolverInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub available: bool,
    pub version: Option<String>,
    pub path: Option<String>,
    pub reason: Option<String>,
}

const METHODS: &[(&str, &[(&str, &str)])] = &[
    (
        "gurobi",
        &[
            ("barrier", "Barrier"),
            ("barrier_crossover", "Barrier + crossover"),
            ("concurrent", "Concurrent"),
            ("dual_simplex", "Dual simplex"),
            ("primal_simplex", "Primal simplex"),
            ("automatic", "Automatic"),
        ],
    ),
    (
        "highs",
        &[
            ("barrier", "Interior point"),
            ("barrier_crossover", "Interior point + crossover"),
            ("dual_simplex", "Dual simplex"),
            ("primal_simplex", "Primal simplex"),
            ("automatic", "Automatic"),
        ],
    ),
    (
        "cplex",
        &[
            ("barrier", "Barrier"),
            ("barrier_crossover", "Barrier + crossover"),
            ("concurrent", "Concurrent"),
            ("dual_simplex", "Dual simplex"),
            ("primal_simplex", "Primal simplex"),
            ("automatic", "Automatic"),
        ],
    ),
    (
        "xpress",
        &[
            ("barrier", "Barrier"),
            ("barrier_crossover", "Barrier + crossover"),
            ("dual_simplex", "Dual simplex"),
            ("primal_simplex", "Primal simplex"),
            ("automatic", "Automatic"),
        ],
    ),
];

fn methods(id: &str) -> &'static [(&'static str, &'static str)] {
    METHODS
        .iter()
        .find(|(solver, _)| *solver == id)
        .map_or(&[], |(_, methods)| methods)
}

fn native(id: &'static str, name: &'static str, info: Result<tulipa_energy_model::solve_model::native::NativeLibraryInfo, Box<dyn std::error::Error>>) -> SolverInfo {
    match info {
        Ok(info) => SolverInfo {
            id,
            name,
            available: true,
            version: Some(info.version),
            path: Some(info.path.display().to_string()),
            reason: None,
        },
        Err(error) => SolverInfo {
            id,
            name,
            available: false,
            version: None,
            path: None,
            reason: Some(error.to_string()),
        },
    }
}

fn detect_all() -> Vec<SolverInfo> {
    vec![
        native("gurobi", "Gurobi", gurobi::library_info()),
        SolverInfo {
            id: "highs",
            name: "HiGHS",
            available: true,
            version: None,
            path: None,
            reason: None,
        },
        native("cplex", "CPLEX", cplex::library_info()),
        native("xpress", "Xpress", xpress::library_info()),
    ]
}

/// Solvers found on this computer, detected once per process. Gurobi comes
/// first so it is the default when installed, as in the Julia interface.
pub fn detected() -> &'static [SolverInfo] {
    static DETECTED: OnceLock<Vec<SolverInfo>> = OnceLock::new();
    DETECTED.get_or_init(detect_all)
}

pub fn options() -> Vec<Value> {
    let mut solvers: Vec<&SolverInfo> = detected().iter().collect();
    solvers.sort_by_key(|solver| !solver.available);
    solvers
        .into_iter()
        .map(|solver| {
            let label = match (&solver.version, solver.available) {
                (Some(version), true) => format!("{} {version}", solver.name),
                (_, true) => format!("{} (bundled)", solver.name),
                (_, false) => format!("{} (not installed)", solver.name),
            };
            json!({
                "id": solver.id,
                "label": label,
                "available": solver.available,
                "version": solver.version,
                "path": solver.path,
                "reason": solver.reason,
                "methods": methods(solver.id)
                    .iter()
                    .map(|(id, label)| json!({ "id": id, "label": label }))
                    .collect::<Vec<_>>(),
            })
        })
        .collect()
}

pub fn method_ids(id: &str) -> Vec<&'static str> {
    methods(id).iter().map(|(method, _)| *method).collect()
}

fn int(value: i64) -> Toml {
    Toml::Integer(value)
}

fn float(value: f64) -> Toml {
    Toml::Float(value)
}

fn text(value: &str) -> Toml {
    Toml::String(value.to_owned())
}

/// Solver parameters for a run. `log_file` receives the solver log when the
/// solver supports writing one; otherwise the log goes to standard output.
pub fn parameters(config: &RunConfig, log_file: &Path) -> Table {
    let mut table = Table::new();
    let method = config.solve_method.as_str();
    let crossover = method == "barrier_crossover";
    let threads = config.threads as i64;
    let log = log_file.display().to_string();
    match config.solver.as_str() {
        "gurobi" => {
            let method = match method {
                "barrier" | "barrier_crossover" => 2,
                "concurrent" => 3,
                "dual_simplex" => 1,
                "primal_simplex" => 0,
                _ => -1,
            };
            table.insert("Method".into(), int(method));
            if method == 2 {
                table.insert("Crossover".into(), int(if crossover { -1 } else { 0 }));
            }
            table.insert("Threads".into(), int(threads));
            if config.time_limit > 0.0 {
                table.insert("TimeLimit".into(), float(config.time_limit));
            }
            table.insert("FeasibilityTol".into(), float(config.feasibility_tol));
            table.insert("OptimalityTol".into(), float(config.optimality_tol));
            table.insert("BarConvTol".into(), float(config.bar_conv_tol));
            table.insert("NumericFocus".into(), int(config.numeric_focus));
            // -1 means "Automatic" in the UI: leave Gurobi's own default.
            for (name, value) in [
                ("Presolve", config.presolve),
                ("ScaleFlag", config.scale_flag),
                ("AggFill", config.agg_fill),
                ("BarHomogeneous", config.bar_homogeneous),
                ("DualReductions", config.dual_reductions),
            ] {
                if value >= 0 {
                    table.insert(name.into(), int(value));
                }
            }
            table.insert("LogToConsole".into(), int(0));
            table.insert("LogFile".into(), text(&log));
        }
        "highs" => {
            let (solver, strategy) = match method {
                "barrier" | "barrier_crossover" => ("ipm", None),
                "dual_simplex" => ("simplex", Some(1)),
                "primal_simplex" => ("simplex", Some(4)),
                _ => ("choose", None),
            };
            table.insert("solver".into(), text(solver));
            if let Some(strategy) = strategy {
                table.insert("simplex_strategy".into(), int(strategy));
            }
            if solver == "ipm" {
                table.insert("run_crossover".into(), text(if crossover { "on" } else { "off" }));
            }
            table.insert("threads".into(), int(threads));
            if config.time_limit > 0.0 {
                table.insert("time_limit".into(), float(config.time_limit));
            }
            table.insert("primal_feasibility_tolerance".into(), float(config.feasibility_tol));
            table.insert("dual_feasibility_tolerance".into(), float(config.optimality_tol));
            table.insert("ipm_optimality_tolerance".into(), float(config.bar_conv_tol));
            let presolve = match config.presolve {
                0 => "off",
                -1 => "choose",
                _ => "on",
            };
            table.insert("presolve".into(), text(presolve));
            table.insert("output_flag".into(), Toml::Boolean(true));
            table.insert("log_to_console".into(), Toml::Boolean(false));
            table.insert("log_file".into(), text(&log));
        }
        "cplex" => {
            let algorithm = match method {
                "barrier" | "barrier_crossover" => 4,
                "concurrent" => 6,
                "dual_simplex" => 2,
                "primal_simplex" => 1,
                _ => 0,
            };
            table.insert("CPXPARAM_LPMethod".into(), int(algorithm));
            if method == "barrier" {
                table.insert("CPXPARAM_SolutionType".into(), int(2));
            }
            table.insert("CPXPARAM_Threads".into(), int(threads));
            if config.time_limit > 0.0 {
                table.insert("CPXPARAM_TimeLimit".into(), float(config.time_limit));
            }
            table.insert("CPXPARAM_Simplex_Tolerances_Feasibility".into(), float(config.feasibility_tol));
            table.insert("CPXPARAM_Simplex_Tolerances_Optimality".into(), float(config.optimality_tol));
            table.insert("CPXPARAM_Barrier_ConvergeTol".into(), float(config.bar_conv_tol));
            if config.presolve == 0 {
                table.insert("CPXPARAM_Preprocessing_Presolve".into(), int(0));
            }
            table.insert("CPXPARAM_ScreenOutput".into(), int(1));
        }
        "xpress" => {
            let algorithm = match method {
                "barrier" | "barrier_crossover" => 4,
                "dual_simplex" => 2,
                "primal_simplex" => 3,
                _ => 1,
            };
            table.insert("DEFAULTALG".into(), int(algorithm));
            if method == "barrier" {
                table.insert("CROSSOVER".into(), int(0));
            }
            table.insert("THREADS".into(), int(threads));
            if config.time_limit > 0.0 {
                table.insert("MAXTIME".into(), int(-(config.time_limit.ceil() as i64)));
            }
            table.insert("FEASTOL".into(), float(config.feasibility_tol));
            table.insert("OPTIMALITYTOL".into(), float(config.optimality_tol));
            table.insert("BARGAPSTOP".into(), float(config.bar_conv_tol));
            if config.presolve == 0 {
                table.insert("PRESOLVE".into(), int(0));
            }
            table.insert("OUTPUTLOG".into(), int(1));
        }
        _ => {}
    }
    table
}

/// Whether the solver writes its log to `log_file` (otherwise to stdout).
pub fn writes_log_file(solver: &str) -> bool {
    matches!(solver, "gurobi" | "highs")
}

pub fn make(solver: &str, parameters: Table) -> Result<Box<dyn Solver>, String> {
    match solver {
        "gurobi" => Ok(Box::new(gurobi::GurobiSolver { parameters })),
        "highs" => Ok(Box::new(highs::HighsSolver { parameters })),
        "cplex" => Ok(Box::new(cplex::CplexSolver { parameters })),
        "xpress" => Ok(Box::new(xpress::XpressSolver { parameters })),
        other => Err(format!("unknown solver: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highs_is_always_available() {
        let highs = detected().iter().find(|solver| solver.id == "highs").unwrap();
        assert!(highs.available);
        assert!(method_ids("gurobi").contains(&"barrier_crossover"));
    }
}
