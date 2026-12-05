use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io;
use std::path::Path;

use super::create::{create_initial_storage_parameters, create_window_connection};
use super::update::{update_initial_storage_levels, update_profiles};
use super::utils::{copy_table, save_window_table, validate_rolling_horizon_input};
use crate::create_model::{compile_model_with_metadata, compile_rolling_model};
use crate::io::export_solution_to_csv_files;
use crate::matrix::{SparseModel, VariableType};
use crate::solve_model::{fixed_integer_duals, save_solution, Solver, TerminationStatus};
use duckdb::Connection;

#[derive(Debug)]
pub struct RollingWindow {
    pub id: i32,
    pub start: i32,
    pub objective: Option<f64>,
}

/// Size of the internal window model, counted as JuMP counts upstream's
/// internal rolling horizon model: its `JuMP.Parameter`s (one per profile per
/// window timestep and one per initial storage level) are variables
/// constrained to the `Parameter` set. This port substitutes the parameter
/// values as constants, so they are added to the counts of the window model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RollingModelInfo {
    pub num_variables: usize,
    pub num_bound_constraints: usize,
    pub num_structural_constraints: usize,
}

#[derive(Debug)]
pub struct RollingHorizonResult {
    pub status: TerminationStatus,
    pub solved: bool,
    pub windows: Vec<RollingWindow>,
    /// `None` until a window model was built.
    pub model_info: Option<RollingModelInfo>,
}

/// Upstream's `show(io, ::EnergyProblem)` for the problem returned by
/// `run_rolling_horizon`. The full problem is never solved as a whole, so its
/// objective value is `NaN` and no objective breakdown is printed.
impl fmt::Display for RollingHorizonResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "EnergyProblem:")?;
        match &self.model_info {
            Some(info) => {
                writeln!(f, "  - Solved using rolling horizon. Internal model info:")?;
                writeln!(f, "    - Number of variables: {}", info.num_variables)?;
                writeln!(
                    f,
                    "    - Number of constraints for variable bounds: {}",
                    info.num_bound_constraints
                )?;
                writeln!(
                    f,
                    "    - Number of structural constraints: {}",
                    info.num_structural_constraints
                )?;
            }
            None => writeln!(f, "  - Model not created!")?,
        }
        if self.solved {
            writeln!(f, "  - Model solved!")?;
            writeln!(
                f,
                "    - Termination status: {}",
                moi_termination_status(&self.status)
            )?;
            writeln!(f, "    - Objective value: NaN")
        } else if self.status == TerminationStatus::Infeasible {
            writeln!(f, "  - Model is infeasible!")
        } else {
            writeln!(f, "  - Model not solved!")
        }
    }
}

/// The `MOI.TerminationStatusCode` name upstream prints.
fn moi_termination_status(status: &TerminationStatus) -> &str {
    match status {
        TerminationStatus::Optimal => "OPTIMAL",
        TerminationStatus::Infeasible => "INFEASIBLE",
        TerminationStatus::Unbounded => "DUAL_INFEASIBLE",
        TerminationStatus::InfeasibleOrUnbounded => "INFEASIBLE_OR_UNBOUNDED",
        TerminationStatus::Limit => "OTHER_LIMIT",
        TerminationStatus::Other(status) => status,
    }
}

fn rolling_model_info(
    window: &Connection,
    model: &SparseModel,
    window_length: i32,
) -> Result<RollingModelInfo, Box<dyn Error>> {
    let profiles: usize = window.query_row(
        "SELECT count(*) FROM (SELECT DISTINCT profile_name, milestone_year, rep_period
         FROM profiles_rep_periods)",
        [],
        |row| row.get(0),
    )?;
    let initial_storage_levels: usize = window.query_row(
        "SELECT count(*) FROM param_initial_storage_level",
        [],
        |row| row.get(0),
    )?;
    let parameters = profiles * usize::try_from(window_length)? + initial_storage_levels;
    let bounds: usize = model
        .variables
        .iter()
        .map(|variable| {
            usize::from(variable.lower.is_finite())
                + usize::from(variable.upper.is_finite())
                + usize::from(variable.kind == VariableType::Integer)
        })
        .sum();
    Ok(RollingModelInfo {
        num_variables: model.variables.len() + parameters,
        num_bound_constraints: bounds + parameters,
        num_structural_constraints: model.constraints.len(),
    })
}

/// Solve fixed-size, periodically wrapped windows and save each committed prefix.
/// Unlike JuMP/POI, the solver-neutral port rebuilds each window rather than
/// retaining a symbolic parameter model. Storage state and cycling semantics are
/// unchanged.
pub fn run_rolling_horizon(
    connection: &Connection,
    solver: &(impl Solver + ?Sized),
    move_forward: i32,
    window_length: i32,
    save_rolling_solution: bool,
    compute_duals: bool,
    output_folder: Option<&Path>,
) -> Result<RollingHorizonResult, Box<dyn Error>> {
    let full = compile_model_with_metadata(connection)?;
    validate_rolling_horizon_input(connection, move_forward, window_length)?;
    let horizon: Option<i32> = connection.query_row(
        "SELECT max(timestep) FROM profiles_rep_periods",
        [],
        |row| row.get(0),
    )?;
    let horizon = horizon.filter(|&n| n > 0).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "rolling horizon requires nonempty profiles",
        )
    })?;
    connection.execute_batch(
        "CREATE OR REPLACE TABLE rolling_horizon_window (
         id INTEGER,window_start INTEGER,move_forward INTEGER,opt_window_length INTEGER,objective_value DOUBLE)",
    )?;
    let mut initial_levels = BTreeMap::new();
    let mut result = RollingHorizonResult {
        status: TerminationStatus::Other("not started".into()),
        solved: true,
        windows: Vec::new(),
        model_info: None,
    };
    for (index, start) in (1..=horizon)
        .step_by(usize::try_from(move_forward)?)
        .enumerate()
    {
        let id = i32::try_from(index + 1)?;
        let window = create_window_connection(connection, window_length)?;
        update_profiles(connection, &window, start, window_length)?;
        let compiled = compile_rolling_model(&window, &initial_levels)?;
        create_initial_storage_parameters(&window)?;
        result.model_info = Some(rolling_model_info(&window, &compiled.model, window_length)?);
        let mut solved = solver.solve(&compiled.model)?;
        let objective = solved.solution.as_ref().map(|s| s.objective);
        connection.execute(
            "INSERT INTO rolling_horizon_window VALUES (?,?,?,?,?)",
            duckdb::params![id, start, move_forward, window_length, objective],
        )?;
        result.windows.push(RollingWindow {
            id,
            start,
            objective,
        });
        result.status = solved.status;
        let Some(solution) = solved.solution.as_mut() else {
            eprintln!(
                "Rolling horizon window {id} has no feasible solution ({}).",
                solved.solver_status
            );
            result.solved = false;
            break;
        };
        if compute_duals && solution.dual_rows.is_none() {
            let (columns, rows) = fixed_integer_duals(solver, &compiled.model, solution)?;
            solution.dual_columns = Some(columns);
            solution.dual_rows = Some(rows);
        }
        save_solution(&window, &compiled, solution, compute_duals)?;
        for table in &full.variable_tables {
            if table.variables.is_empty() {
                continue;
            }
            save_window_table(
                connection,
                &window,
                table.table_name,
                &["solution".into()],
                start,
                move_forward,
                horizon,
                save_rolling_solution.then_some(id),
            )?;
        }
        if compute_duals {
            let mut columns: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            for attachment in &full.constraint_attachments {
                if !attachment.rows.is_empty() {
                    columns
                        .entry(attachment.table_name)
                        .or_default()
                        .push(format!("dual_{}", attachment.name));
                }
            }
            for (table, columns) in columns {
                save_window_table(
                    connection,
                    &window,
                    table,
                    &columns,
                    start,
                    move_forward,
                    horizon,
                    None,
                )?;
            }
        }
        copy_table(&window, connection, "obj_breakdown", "obj_breakdown")?;
        copy_table(
            &window,
            connection,
            "param_initial_storage_level",
            "param_initial_storage_level",
        )?;
        initial_levels = update_initial_storage_levels(&window, &compiled, solution, move_forward)?;
    }
    if result.solved {
        if let Some(folder) = output_folder {
            export_solution_to_csv_files(connection, folder)?;
        }
    }
    Ok(result)
}
