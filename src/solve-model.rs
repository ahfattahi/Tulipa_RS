use std::error::Error;
use std::io;

use duckdb::{params, Connection};

use crate::create_model::CompiledModel;
use crate::matrix::SparseModel;
use crate::utils::quote_identifier;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminationStatus {
    Optimal,
    Infeasible,
    Unbounded,
    InfeasibleOrUnbounded,
    Limit,
    Other(String),
}

#[derive(Debug, Clone)]
pub struct Solution {
    pub objective: f64,
    pub primal_columns: Vec<f64>,
    pub primal_rows: Vec<f64>,
    pub dual_columns: Option<Vec<f64>>,
    pub dual_rows: Option<Vec<f64>>,
}

#[derive(Debug, Clone)]
pub struct SolveResult {
    pub status: TerminationStatus,
    pub solver_status: String,
    pub solution: Option<Solution>,
}

pub trait Solver {
    fn solve(&self, model: &SparseModel) -> Result<SolveResult, Box<dyn Error>>;
}

/// Fix the integer variables to an incumbent and solve the resulting LP.
/// The returned duals belong to the fixed LP, not the original MIP.
pub fn fixed_integer_duals(
    solver: &(impl Solver + ?Sized),
    model: &SparseModel,
    incumbent: &Solution,
) -> Result<(Vec<f64>, Vec<f64>), Box<dyn Error>> {
    if incumbent.primal_columns.len() != model.variables.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incumbent has incorrect column count",
        )
        .into());
    }
    let mut fixed = model.clone();
    for (variable, &value) in fixed.variables.iter_mut().zip(&incumbent.primal_columns) {
        if variable.kind == crate::matrix::VariableType::Integer {
            let rounded = value.round();
            if !value.is_finite()
                || (value - rounded).abs() > 1e-5
                || rounded < variable.lower
                || rounded > variable.upper
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid integer incumbent for {}", variable.name),
                )
                .into());
            }
            variable.lower = rounded;
            variable.upper = rounded;
            variable.kind = crate::matrix::VariableType::Continuous;
        }
    }
    let result = solver.solve(&fixed)?;
    if result.status != TerminationStatus::Optimal {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!(
                "fixed-integer LP did not solve optimally: {}",
                result.solver_status
            ),
        )
        .into());
    }
    let solution = result.solution.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "fixed-integer LP has no solution",
        )
    })?;
    let columns = solution.dual_columns.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "fixed-integer LP has no column duals",
        )
    })?;
    let rows = solution.dual_rows.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "fixed-integer LP has no row duals",
        )
    })?;
    if columns.len() != model.variables.len()
        || rows.len() != model.constraints.len()
        || columns.iter().chain(&rows).any(|value| !value.is_finite())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "fixed-integer LP has invalid dual dimensions or values",
        )
        .into());
    }
    Ok((columns, rows))
}

#[path = "solvers/native.rs"]
pub mod native;

#[path = "solvers/gurobi.rs"]
pub mod gurobi;

#[path = "solvers/cplex.rs"]
pub mod cplex;

#[path = "solvers/xpress.rs"]
pub mod xpress;

/// Save primal values to the variable tables produced on the same connection by
/// `compile_model_with_metadata`. The input and index tables must not be changed
/// between compilation and saving.
pub fn save_variable_solution(
    connection: &Connection,
    compiled: &CompiledModel,
    solution: &Solution,
) -> Result<(), Box<dyn Error>> {
    persist_solution(connection, compiled, solution, false, None)
}

/// Save primal values, upstream objective breakdown expressions and optional row
/// duals atomically. MIP duals must first be recovered with fixed_integer_duals.
pub fn save_solution(
    connection: &Connection,
    compiled: &CompiledModel,
    solution: &Solution,
    compute_duals: bool,
) -> Result<(), Box<dyn Error>> {
    let duals = if compute_duals {
        Some(solution.dual_rows.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "solution has no row duals; recover fixed-integer LP duals before saving",
            )
        })?)
    } else {
        None
    };
    persist_solution(connection, compiled, solution, true, duals)
}

fn persist_solution(
    connection: &Connection,
    compiled: &CompiledModel,
    solution: &Solution,
    include_objective: bool,
    duals: Option<&[f64]>,
) -> Result<(), Box<dyn Error>> {
    let columns = compiled.model.variables.len();
    if solution.primal_columns.len() != columns
        || solution.primal_columns.iter().any(|v| !v.is_finite())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid primal solution length or value",
        )
        .into());
    }
    let mut seen = vec![false; columns];
    for table in &compiled.variable_tables {
        for id in &table.variables {
            let entry = seen.get_mut(id.0).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "variable mapping index out of bounds",
                )
            })?;
            if *entry {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "duplicate variable mapping index",
                )
                .into());
            }
            *entry = true;
        }
    }
    if seen.iter().any(|seen| !seen) {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "incomplete variable mapping").into(),
        );
    }
    if let Some(duals) = duals {
        if duals.len() != compiled.model.constraints.len() || duals.iter().any(|v| !v.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid row dual dimensions or values",
            )
            .into());
        }
    }

    let transaction = connection.unchecked_transaction()?;
    transaction
        .execute_batch("CREATE TEMP TABLE tulipa_solution_staging (id BIGINT, value DOUBLE)")?;
    for table in &compiled.variable_tables {
        let name = quote_identifier(table.table_name);
        let (count, distinct, min, max): (i64, i64, Option<i64>, Option<i64>) = transaction
            .query_row(
                &format!("SELECT count(*), count(DISTINCT id), min(id), max(id) FROM {name}"),
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
        let expected = i64::try_from(table.variables.len())?;
        if count != expected
            || distinct != expected
            || (expected > 0 && (min != Some(1) || max != Some(expected)))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "variable table {} no longer matches compiled indices",
                    table.table_name
                ),
            )
            .into());
        }
        if expected == 0 {
            continue;
        }
        {
            let mut appender = transaction.appender_to_catalog_and_db(
                "tulipa_solution_staging",
                "temp",
                "main",
            )?;
            for (row, id) in table.variables.iter().enumerate() {
                let id_number = i64::try_from(row + 1)?;
                appender.append_row(params![id_number, solution.primal_columns[id.0]])?;
            }
            appender.flush()?;
        }
        transaction.execute_batch(&format!(
            "UPDATE {name} SET solution = staging.value FROM tulipa_solution_staging staging WHERE {name}.id = staging.id;
             DELETE FROM tulipa_solution_staging"
        ))?;
    }
    if include_objective {
        let mut statement = transaction.prepare("SELECT name FROM obj_breakdown ORDER BY name")?;
        let names = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<duckdb::Result<Vec<_>>>()?;
        let mut expected = compiled
            .objective_components
            .iter()
            .map(|c| c.name.clone())
            .collect::<Vec<_>>();
        expected.sort();
        if names != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "obj_breakdown no longer matches compiled objective",
            )
            .into());
        }
        for component in &compiled.objective_components {
            let mut value = component.constant;
            for &(id, coefficient) in &component.terms {
                let primal = solution.primal_columns.get(id.0).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "objective mapping index out of bounds",
                    )
                })?;
                value += coefficient * primal;
            }
            if !value.is_finite() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "nonfinite objective breakdown",
                )
                .into());
            }
            transaction.execute(
                "UPDATE obj_breakdown SET value=? WHERE name=?",
                params![value, component.name],
            )?;
        }
    }
    if let Some(duals) = duals {
        // DuckDB fails the commit when a table is altered after it was
        // updated in the same transaction, so add every dual column first.
        for attachment in &compiled.constraint_attachments {
            if attachment.rows.is_empty() {
                continue;
            }
            transaction.execute_batch(&format!(
                "ALTER TABLE {} ADD COLUMN IF NOT EXISTS {} DOUBLE",
                quote_identifier(attachment.table_name),
                quote_identifier(&format!("dual_{}", attachment.name))
            ))?;
        }
        for attachment in &compiled.constraint_attachments {
            if attachment.rows.is_empty() {
                continue;
            }
            let table = quote_identifier(attachment.table_name);
            let column = quote_identifier(&format!("dual_{}", attachment.name));
            let expected = i64::try_from(attachment.rows.len())?;
            let (count, distinct, min, max): (i64, i64, Option<i64>, Option<i64>) = transaction
                .query_row(
                    &format!("SELECT count(*), count(DISTINCT id), min(id), max(id) FROM {table}"),
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )?;
            if count != expected || distinct != expected || min != Some(1) || max != Some(expected)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "constraint table {} no longer matches compiled indices",
                        attachment.table_name
                    ),
                )
                .into());
            }
            {
                let mut appender = transaction.appender_to_catalog_and_db(
                    "tulipa_solution_staging",
                    "temp",
                    "main",
                )?;
                for (id, &row) in attachment.rows.iter().enumerate() {
                    let value = duals.get(row).ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "constraint mapping index out of bounds",
                        )
                    })?;
                    appender.append_row(params![i64::try_from(id + 1)?, value])?;
                }
                appender.flush()?;
            }
            transaction.execute_batch(&format!(
                "UPDATE {table} SET {column} = staging.value FROM tulipa_solution_staging staging WHERE {table}.id = staging.id;
                 DELETE FROM tulipa_solution_staging"
            ))?;
        }
    }
    transaction.execute_batch("DROP TABLE tulipa_solution_staging")?;
    transaction.commit()?;
    Ok(())
}

#[cfg(feature = "highs-solver")]
pub mod highs {
    use std::error::Error;
    use std::ffi::CStr;
    use std::io;

    use ::highs::{ColProblem, HighsModelStatus, HighsSolutionStatus, Model, Sense};
    use toml::{Table, Value};

    use crate::matrix::{ObjectiveSense, SparseModel, VariableType};
    use crate::mps::validate_model;

    use super::{Solution, SolveResult, Solver, TerminationStatus};

    #[derive(Debug, Default)]
    pub struct HighsSolver {
        pub parameters: Table,
    }

    fn failure(message: impl Into<String>) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, message.into())
    }

    impl Solver for HighsSolver {
        fn solve(&self, sparse: &SparseModel) -> Result<SolveResult, Box<dyn Error>> {
            validate_model(sparse)?;
            let mut problem = ColProblem::new();
            let rows: Vec<_> = sparse
                .constraints
                .iter()
                .map(|row| problem.add_row(row.lower..=row.upper))
                .collect();
            for (column, variable) in sparse.variables.iter().enumerate() {
                let entries = (sparse.column_starts[column]..sparse.column_starts[column + 1])
                    .map(|offset| (rows[sparse.row_indices[offset]], sparse.values[offset]));
                problem.add_column_with_integrality(
                    variable.objective,
                    variable.lower..=variable.upper,
                    entries,
                    variable.kind == VariableType::Integer,
                );
            }
            let mut model = Model::try_new(problem)
                .map_err(|status| failure(format!("HiGHS model creation failed: {status:?}")))?;
            model.set_sense(match sparse.sense {
                ObjectiveSense::Minimize => Sense::Minimise,
                ObjectiveSense::Maximize => Sense::Maximise,
            });
            for (name, value) in &self.parameters {
                let outcome = match value {
                    Value::Boolean(value) => model.try_set_option(name.as_str(), *value),
                    Value::Integer(value) => {
                        let number = i32::try_from(*value).map_err(|_| {
                            failure(format!(
                                "HiGHS option {name} is outside the 32-bit integer range"
                            ))
                        })?;
                        model.try_set_option(name.as_str(), number)
                    }
                    Value::Float(value) => model.try_set_option(name.as_str(), *value),
                    Value::String(value) => model.try_set_option(name.as_str(), value.as_str()),
                    _ => {
                        return Err(
                            failure(format!("unsupported HiGHS option value for {name}")).into(),
                        )
                    }
                };
                outcome
                    .map_err(|error| failure(format!("invalid HiGHS option {name}: {error}")))?;
            }
            let solved = model
                .try_solve()
                .map_err(|status| failure(format!("HiGHS solve failed: {status:?}")))?;
            let status = solved.status();
            let termination = match status {
                HighsModelStatus::Optimal => TerminationStatus::Optimal,
                HighsModelStatus::Infeasible => TerminationStatus::Infeasible,
                HighsModelStatus::Unbounded => TerminationStatus::Unbounded,
                HighsModelStatus::UnboundedOrInfeasible => TerminationStatus::InfeasibleOrUnbounded,
                HighsModelStatus::ReachedTimeLimit
                | HighsModelStatus::ReachedIterationLimit
                | HighsModelStatus::ReachedSolutionLimit
                | HighsModelStatus::ReachedInterrupt
                | HighsModelStatus::ReachedMemoryLimit
                | HighsModelStatus::ObjectiveBound
                | HighsModelStatus::ObjectiveTarget => TerminationStatus::Limit,
                other => TerminationStatus::Other(format!("{other:?}")),
            };
            let solution = if solved.primal_solution_status() == HighsSolutionStatus::Feasible {
                let values = solved.get_solution();
                let dual_status = solved
                    .int_info_value(CStr::from_bytes_with_nul(b"dual_solution_status\0")?)
                    .map_err(|status| {
                        failure(format!("HiGHS dual status unavailable: {status:?}"))
                    })?;
                let dual_available = dual_status == 2;
                Some(Solution {
                    objective: solved.objective_value() + sparse.objective_constant,
                    primal_columns: values.columns().to_vec(),
                    primal_rows: values.rows().to_vec(),
                    dual_columns: dual_available.then(|| values.dual_columns().to_vec()),
                    dual_rows: dual_available.then(|| values.dual_rows().to_vec()),
                })
            } else {
                None
            };
            Ok(SolveResult {
                status: termination,
                solver_status: format!("{status:?}"),
                solution,
            })
        }
    }
}
