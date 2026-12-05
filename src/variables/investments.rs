use std::fmt;

use duckdb::Connection;

use crate::matrix::{ModelBuilder, ModelError, Variable, VariableId, VariableType};

#[derive(Debug)]
pub enum InvestmentError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: String, id: i64 },
}

impl fmt::Display for InvestmentError {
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

impl std::error::Error for InvestmentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::InvalidIndex { .. } => None,
        }
    }
}

impl From<duckdb::Error> for InvestmentError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ModelError> for InvestmentError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

#[derive(Debug)]
pub struct InvestmentVariables {
    pub flows: Vec<VariableId>,
    pub assets: Vec<VariableId>,
    pub assets_energy: Vec<VariableId>,
}

fn investment_bounds(
    minimum: Option<f64>,
    maximum: Option<f64>,
    capacity: f64,
    integer: bool,
) -> (f64, f64) {
    if capacity == 0.0 {
        return (0.0, f64::INFINITY);
    }
    let lower = minimum.map(|limit| limit / capacity);
    let upper = maximum.map(|limit| limit / capacity);
    (
        lower.map_or(0.0, |value| if integer { value.ceil() } else { value }),
        upper.map_or(
            f64::INFINITY,
            |value| {
                if integer {
                    value.floor()
                } else {
                    value
                }
            },
        ),
    )
}

fn read_investment_variables(
    connection: &Connection,
    table: &str,
    energy: bool,
    flow: bool,
) -> Result<Vec<Variable>, InvestmentError> {
    // Upstream only reads attribute columns per row, so an empty table may omit them.
    let count: i64 = connection.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let (keys, integer, capacity, minimum, maximum) = if energy {
        (
            "asset, NULL AS to_asset",
            "investment_integer_storage_energy",
            "capacity_storage_energy",
            "investment_min_limit_storage_energy",
            "investment_max_limit_storage_energy",
        )
    } else if flow {
        (
            "from_asset, to_asset",
            "investment_integer",
            "capacity",
            "investment_min_limit",
            "investment_max_limit",
        )
    } else {
        (
            "asset, NULL AS to_asset",
            "investment_integer",
            "capacity",
            "investment_min_limit",
            "investment_max_limit",
        )
    };
    let mut statement = connection.prepare(&format!(
        "SELECT id, {keys}, milestone_year, {integer}, {capacity}, {minimum}, {maximum}
         FROM {table} ORDER BY id"
    ))?;
    let mut rows = statement.query([])?;
    let mut variables = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(variables.len() + 1) {
            return Err(InvestmentError::InvalidIndex {
                table: table.to_owned(),
                id,
            });
        }
        let asset: String = row.get(1)?;
        let to = if flow {
            Some(row.get::<_, String>(2)?)
        } else {
            None
        };
        let year: i32 = row.get(3)?;
        let integer: bool = row.get(4)?;
        let capacity: f64 = row.get(5)?;
        let minimum: Option<f64> = row.get(6)?;
        let maximum: Option<f64> = row.get(7)?;
        let (lower, upper) = investment_bounds(minimum, maximum, capacity, integer);
        let name = match to {
            Some(to) => format!("flows_investment[{year},({asset:?}, {to:?})]"),
            None if energy => format!("assets_investment_energy[{year},{asset}]"),
            None => format!("assets_investment[{year},{asset}]"),
        };
        variables.push(Variable {
            name,
            lower,
            upper,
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

pub fn add_investment_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<InvestmentVariables, InvestmentError> {
    let flows = read_investment_variables(connection, "var_flows_investment", false, true)?;
    let assets = read_investment_variables(connection, "var_assets_investment", false, false)?;
    let assets_energy =
        read_investment_variables(connection, "var_assets_investment_energy", true, false)?;
    let mut add = |variables: Vec<Variable>| {
        variables
            .into_iter()
            .map(|variable| model.add_variable(variable).map_err(InvestmentError::from))
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(InvestmentVariables {
        flows: add(flows)?,
        assets: add(assets)?,
        assets_energy: add(assets_energy)?,
    })
}
