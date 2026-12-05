use std::fmt;

use duckdb::Connection;

use crate::matrix::{ModelBuilder, ModelError, Variable, VariableId, VariableType};

#[derive(Debug)]
pub enum FlowError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex(i64),
    MissingVintageMethod(i64),
}

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex(id) => write!(f, "flow indices are not contiguous at id {id}"),
            Self::MissingVintageMethod(id) => write!(f, "flow {id} has no vintage method"),
        }
    }
}

impl std::error::Error for FlowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}

impl From<duckdb::Error> for FlowError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ModelError> for FlowError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub fn add_flow_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<Vec<VariableId>, FlowError> {
    let mut statement = connection.prepare(
        "SELECT v.id, v.from_asset, v.to_asset, v.milestone_year, v.rep_period, \
         v.time_block_start, v.time_block_end, f.is_transport, a.vintage_method \
         FROM var_flow AS v \
         LEFT JOIN flow AS f ON f.from_asset = v.from_asset AND f.to_asset = v.to_asset \
         LEFT JOIN asset AS a ON a.asset = v.from_asset ORDER BY v.id",
    )?;
    let mut rows = statement.query([])?;
    let mut variables = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(variables.len() + 1) {
            return Err(FlowError::InvalidIndex(id));
        }

        let from: String = row.get(1)?;
        let to: String = row.get(2)?;
        let year: i32 = row.get(3)?;
        let period: i32 = row.get(4)?;
        let start: i32 = row.get(5)?;
        let end: i32 = row.get(6)?;
        let is_transport: bool = row.get(7)?;
        let vintage_method: Option<String> = row.get(8)?;
        let lower = if is_transport {
            f64::NEG_INFINITY
        } else if vintage_method
            .as_deref()
            .ok_or(FlowError::MissingVintageMethod(id))?
            == "compact_efficiencies"
        {
            f64::NEG_INFINITY
        } else {
            0.0
        };
        variables.push(Variable {
            name: format!("flow[({from},{to}),{year},{period},{start}:{end}]"),
            lower,
            upper: f64::INFINITY,
            objective: 0.0,
            kind: VariableType::Continuous,
        });
    }
    variables
        .into_iter()
        .map(|variable| model.add_variable(variable).map_err(FlowError::from))
        .collect()
}

pub fn add_vintage_flow_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<Vec<VariableId>, FlowError> {
    let mut statement = connection.prepare(
        "SELECT v.id, v.from_asset, v.to_asset, v.milestone_year, v.commission_year, v.rep_period,
                v.time_block_start, v.time_block_end, f.is_transport
         FROM var_vintage_flow AS v
         LEFT JOIN flow AS f ON f.from_asset = v.from_asset AND f.to_asset = v.to_asset
         ORDER BY v.id",
    )?;
    let mut rows = statement.query([])?;
    let mut variables = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(variables.len() + 1) {
            return Err(FlowError::InvalidIndex(id));
        }
        let from: String = row.get(1)?;
        let to: String = row.get(2)?;
        let year: i32 = row.get(3)?;
        let commission: i32 = row.get(4)?;
        let period: i32 = row.get(5)?;
        let start: i32 = row.get(6)?;
        let end: i32 = row.get(7)?;
        let is_transport: bool = row.get(8)?;
        variables.push(Variable {
            name: format!("vintage_flow[({from},{to}),{year},{commission},{period},{start}:{end}]"),
            lower: if is_transport { f64::NEG_INFINITY } else { 0.0 },
            upper: f64::INFINITY,
            objective: 0.0,
            kind: VariableType::Continuous,
        });
    }
    variables
        .into_iter()
        .map(|variable| model.add_variable(variable).map_err(FlowError::from))
        .collect()
}
