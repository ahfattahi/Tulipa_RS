use std::fmt;

use duckdb::Connection;

use crate::matrix::{ModelBuilder, ModelError, Variable, VariableId, VariableType};

#[derive(Debug)]
pub enum VariableError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: String, id: i64 },
}

impl fmt::Display for VariableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => {
                write!(f, "{table} indices are not contiguous at id {id}")
            }
        }
    }
}

impl std::error::Error for VariableError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::InvalidIndex { .. } => None,
        }
    }
}

impl From<duckdb::Error> for VariableError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ModelError> for VariableError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub fn compute_variables_indices(connection: &Connection) -> duckdb::Result<()> {
    connection.execute_batch(include_str!("../sql/create-variables.sql"))
}

pub(crate) fn read_time_block_variables(
    connection: &Connection,
    table: &str,
    name: &str,
    commitment_integer: bool,
    lower: f64,
) -> Result<Vec<Variable>, VariableError> {
    let integer = if commitment_integer {
        "unit_commitment_integer"
    } else {
        "false"
    };
    let mut statement = connection.prepare(&format!(
        "SELECT id, asset, milestone_year, rep_period, time_block_start, time_block_end, {integer}
         FROM {table} ORDER BY id"
    ))?;
    let mut rows = statement.query([])?;
    let mut variables = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(variables.len() + 1) {
            return Err(VariableError::InvalidIndex {
                table: table.to_owned(),
                id,
            });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let integer: bool = row.get(6)?;
        variables.push(Variable {
            name: format!("{name}[{asset},{year},{period},{start}:{end}]"),
            lower,
            upper: f64::INFINITY,
            objective: 0.0,
            kind: if integer {
                VariableType::Integer
            } else {
                VariableType::Continuous
            },
        });
    }
    Ok(variables)
}

pub(crate) fn add_variables(
    model: &mut ModelBuilder,
    variables: Vec<Variable>,
) -> Result<Vec<VariableId>, VariableError> {
    variables
        .into_iter()
        .map(|variable| model.add_variable(variable).map_err(VariableError::from))
        .collect()
}
