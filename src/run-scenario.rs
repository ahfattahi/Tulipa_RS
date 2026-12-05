use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use std::time::Instant;

use crate::create_model::{compile_model_with_options, CompileOptions, CompiledModel};
use crate::io::export_solution_to_csv_files;
use crate::solve_model::{fixed_integer_duals, save_solution, SolveResult, Solver};
use duckdb::Connection;

#[derive(Debug)]
pub struct ScenarioResult {
    pub compiled: CompiledModel,
    pub result: SolveResult,
    pub timings: BTreeMap<String, f64>,
}

pub fn run_scenario(
    connection: &Connection,
    solver: &(impl Solver + ?Sized),
    output_folder: Option<&Path>,
    compute_duals: bool,
) -> Result<ScenarioResult, Box<dyn Error>> {
    run_scenario_with_options(
        connection,
        solver,
        output_folder,
        compute_duals,
        &CompileOptions::default(),
    )
}

pub fn run_scenario_with_options(
    connection: &Connection,
    solver: &(impl Solver + ?Sized),
    output_folder: Option<&Path>,
    compute_duals: bool,
    options: &CompileOptions,
) -> Result<ScenarioResult, Box<dyn Error>> {
    let (compiled, mut timings) = compile_model_with_options(connection, options)?;
    let start = Instant::now();
    let mut result = solver.solve(&compiled.model)?;
    timings.insert("solve".into(), start.elapsed().as_secs_f64());
    if let Some(solution) = result.solution.as_mut() {
        if compute_duals && solution.dual_rows.is_none() {
            let start = Instant::now();
            let (columns, rows) = fixed_integer_duals(solver, &compiled.model, solution)?;
            solution.dual_columns = Some(columns);
            solution.dual_rows = Some(rows);
            timings.insert("fixed_integer_duals".into(), start.elapsed().as_secs_f64());
        }
        let start = Instant::now();
        save_solution(connection, &compiled, solution, compute_duals)?;
        timings.insert("save_solution".into(), start.elapsed().as_secs_f64());
        if let Some(folder) = output_folder {
            let start = Instant::now();
            export_solution_to_csv_files(connection, folder)?;
            timings.insert("export_solution".into(), start.elapsed().as_secs_f64());
        }
    } else {
        eprintln!(
            "Model has no feasible solution ({}); outputs were not saved.",
            result.solver_status
        );
    }
    Ok(ScenarioResult {
        compiled,
        result,
        timings,
    })
}
