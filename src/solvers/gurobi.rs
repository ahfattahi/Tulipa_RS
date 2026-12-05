use std::error::Error;
use std::io;

use gurobi_rs::{
    attr, parameter::Parameter, ConstrSense, Env, Model, ModelSense, Status, VarType, INFINITY,
};
use toml::{Table, Value};

use crate::matrix::{ObjectiveSense, SparseModel, VariableType};
use crate::mps::validate_model;
use crate::solve_model::{Solution, SolveResult, Solver, TerminationStatus};

#[derive(Debug, Default)]
pub struct GurobiSolver {
    pub parameters: Table,
}

fn bound(value: f64) -> Result<f64, io::Error> {
    if value == f64::INFINITY {
        Ok(INFINITY)
    } else if value == f64::NEG_INFINITY {
        Ok(-INFINITY)
    } else if value.abs() >= INFINITY {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "finite bound exceeds Gurobi infinity",
        ))
    } else {
        Ok(value)
    }
}

struct LoadedModel {
    model: Model,
    constraints: Vec<gurobi_rs::Constr>,
    variables: Vec<gurobi_rs::Var>,
    row_mapping: Vec<Vec<usize>>,
}

/// Size of a model after it has been loaded into Gurobi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GurobiModelSize {
    pub variables: i32,
    pub constraints: i32,
    pub nonzeros: i64,
}

impl GurobiSolver {
    /// Load the model into a Gurobi environment without optimizing it. This
    /// checks the native connection and license, and reports the model size
    /// seen by Gurobi after ranged rows have been split.
    pub fn load_without_optimizing(
        &self,
        sparse: &SparseModel,
    ) -> Result<GurobiModelSize, Box<dyn Error>> {
        let env = self.environment()?;
        let loaded = load(&env, sparse)?;
        Ok(GurobiModelSize {
            variables: loaded.model.get_attr(attr::NumVars)?,
            constraints: loaded.model.get_attr(attr::NumConstrs)?,
            nonzeros: loaded.model.get_attr(attr::DNumNZs)? as i64,
        })
    }

    fn environment(&self) -> Result<Env, Box<dyn Error>> {
        let mut env = Env::empty()?;
        for (name, value) in &self.parameters {
            let parameter = Parameter::new(name.as_str())?;
            match value {
                Value::Boolean(value) => env.set(&parameter, i32::from(*value))?,
                Value::Integer(value) => env.set(&parameter, i32::try_from(*value)?)?,
                Value::Float(value) => env.set(&parameter, *value)?,
                Value::String(value) => env.set(&parameter, value.clone())?,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("unsupported Gurobi option value for {name}"),
                    )
                    .into())
                }
            };
        }
        Ok(env.start()?)
    }
}

fn load(env: &Env, sparse: &SparseModel) -> Result<LoadedModel, Box<dyn Error>> {
    validate_model(sparse)?;
    let mut model = Model::with_env("tulipa", env)?;
    let mut senses = Vec::new();
    let mut rhs = Vec::new();
    let mut row_mapping: Vec<Vec<usize>> = Vec::with_capacity(sparse.constraints.len());
    for row in &sparse.constraints {
        let mut ids = Vec::with_capacity(2);
        if row.lower == row.upper {
            ids.push(senses.len());
            senses.push(ConstrSense::Equal);
            rhs.push(bound(row.lower)?);
        } else {
            if row.lower.is_finite() {
                ids.push(senses.len());
                senses.push(ConstrSense::Greater);
                rhs.push(bound(row.lower)?);
            }
            if row.upper.is_finite() {
                ids.push(senses.len());
                senses.push(ConstrSense::Less);
                rhs.push(bound(row.upper)?);
            }
        }
        row_mapping.push(ids);
    }
    let constraints =
        model.add_constrs_csr(&vec![0; senses.len()], &[], &[], &senses, &rhs, &[])?;
    model.update()?;
    let mut starts = Vec::with_capacity(sparse.variables.len());
    let mut indices = Vec::new();
    let mut values = Vec::new();
    for column in 0..sparse.variables.len() {
        starts.push(i32::try_from(indices.len())?);
        for offset in sparse.column_starts[column]..sparse.column_starts[column + 1] {
            for &row in &row_mapping[sparse.row_indices[offset]] {
                indices.push(i32::try_from(row)?);
                values.push(sparse.values[offset]);
            }
        }
    }
    let objective: Vec<_> = sparse.variables.iter().map(|v| v.objective).collect();
    let lower: Vec<_> = sparse
        .variables
        .iter()
        .map(|v| bound(v.lower))
        .collect::<Result<_, _>>()?;
    let upper: Vec<_> = sparse
        .variables
        .iter()
        .map(|v| bound(v.upper))
        .collect::<Result<_, _>>()?;
    let kinds: Vec<_> = sparse
        .variables
        .iter()
        .map(|v| match v.kind {
            VariableType::Continuous => VarType::Continuous,
            VariableType::Integer => VarType::Integer,
        })
        .collect();
    let variables = model.add_vars_csc(
        &starts,
        &indices,
        &values,
        &objective,
        &lower,
        &upper,
        &kinds,
        &[],
    )?;
    model.set_attr(attr::ObjCon, sparse.objective_constant)?;
    model.set_attr(
        attr::ModelSense,
        match sparse.sense {
            ObjectiveSense::Minimize => ModelSense::Minimize,
            ObjectiveSense::Maximize => ModelSense::Maximize,
        },
    )?;
    model.update()?;
    Ok(LoadedModel {
        model,
        constraints,
        variables,
        row_mapping,
    })
}

impl Solver for GurobiSolver {
    fn solve(&self, sparse: &SparseModel) -> Result<SolveResult, Box<dyn Error>> {
        let env = self.environment()?;
        let LoadedModel {
            mut model,
            constraints,
            variables,
            row_mapping,
        } = load(&env, sparse)?;
        model.optimize()?;
        let status = model.status()?;
        let termination = match status {
            Status::Optimal => TerminationStatus::Optimal,
            Status::Infeasible => TerminationStatus::Infeasible,
            Status::Unbounded => TerminationStatus::Unbounded,
            Status::InfOrUnbd => TerminationStatus::InfeasibleOrUnbounded,
            Status::IterationLimit
            | Status::NodeLimit
            | Status::TimeLimit
            | Status::SolutionLimit
            | Status::Interrupted
            | Status::UserObjLimit
            | Status::WorkLimit
            | Status::MemLimit => TerminationStatus::Limit,
            other => TerminationStatus::Other(format!("{other:?}")),
        };
        let solution = if model.get_attr(attr::SolCount)? > 0 {
            let primal_columns: Vec<f64> =
                model.get_obj_attr_batch(attr::X, variables.iter().copied())?;
            let mut primal_rows = vec![0.0; sparse.constraints.len()];
            for (column, &value) in primal_columns.iter().enumerate() {
                for offset in sparse.column_starts[column]..sparse.column_starts[column + 1] {
                    primal_rows[sparse.row_indices[offset]] += sparse.values[offset] * value;
                }
            }
            let dual_available = status == Status::Optimal
                && !sparse
                    .variables
                    .iter()
                    .any(|v| v.kind == VariableType::Integer);
            let (dual_columns, dual_rows) = if dual_available {
                let columns = model.get_obj_attr_batch(attr::RC, variables.iter().copied())?;
                let gurobi_rows: Vec<f64> =
                    model.get_obj_attr_batch(attr::Pi, constraints.iter().copied())?;
                let rows = row_mapping
                    .iter()
                    .map(|mapping| mapping.iter().map(|&id| gurobi_rows[id]).sum())
                    .collect();
                (Some(columns), Some(rows))
            } else {
                (None, None)
            };
            Some(Solution {
                objective: model.get_attr(attr::ObjVal)?,
                primal_columns,
                primal_rows,
                dual_columns,
                dual_rows,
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
