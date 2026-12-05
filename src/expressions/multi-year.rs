use std::fmt;

use duckdb::Connection;

use crate::matrix::VariableId;

#[derive(Clone, Debug)]
pub struct AffineExpression {
    pub constant: f64,
    pub terms: Vec<(VariableId, f64)>,
}

pub struct MultiYearVariables<'a> {
    pub assets_investment: &'a [VariableId],
    pub assets_decommission: &'a [VariableId],
    pub assets_investment_energy: &'a [VariableId],
    pub assets_decommission_energy: &'a [VariableId],
    pub flows_investment: &'a [VariableId],
    pub flows_decommission: &'a [VariableId],
}

pub struct MultiYearExpressions {
    pub assets_compact: Vec<AffineExpression>,
    pub assets_aggregated: Vec<AffineExpression>,
    pub energy_aggregated: Vec<AffineExpression>,
    pub flow_export_aggregated: Vec<AffineExpression>,
    pub flow_import_aggregated: Vec<AffineExpression>,
}

#[derive(Debug)]
pub enum MultiYearError {
    Database(duckdb::Error),
    InvalidIndex { table: &'static str, id: i64 },
    NonFiniteConstant,
}

impl fmt::Display for MultiYearError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
            Self::NonFiniteConstant => write!(f, "availability constant must be finite"),
        }
    }
}
impl std::error::Error for MultiYearError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            _ => None,
        }
    }
}
impl From<duckdb::Error> for MultiYearError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

fn index(id: i64, length: usize, table: &'static str) -> Result<usize, MultiYearError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < length)
        .ok_or(MultiYearError::InvalidIndex { table, id })
}

fn read_expressions(
    connection: &Connection,
    table: &'static str,
    constant: &'static str,
    investments: &[VariableId],
    decommissions: &[VariableId],
    investment_column: &'static str,
    decommission_column: &'static str,
    investment_is_scalar: bool,
) -> Result<Vec<AffineExpression>, MultiYearError> {
    let mut statement =
        connection.prepare(&format!("SELECT id, {constant} FROM {table} ORDER BY id"))?;
    let mut rows = statement.query([])?;
    let mut expressions = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(expressions.len() + 1) {
            return Err(MultiYearError::InvalidIndex { table, id });
        }
        let constant: f64 = row.get(1)?;
        if !constant.is_finite() {
            return Err(MultiYearError::NonFiniteConstant);
        }
        expressions.push(AffineExpression {
            constant,
            terms: Vec::new(),
        });
    }
    for (column, variables, coefficient, scalar) in [
        (investment_column, investments, 1.0, investment_is_scalar),
        (decommission_column, decommissions, -1.0, false),
    ] {
        let projection = if scalar {
            column.to_owned()
        } else {
            format!("UNNEST({column})")
        };
        let query = format!("SELECT id, variable_id FROM (SELECT id, {projection} AS variable_id FROM {table}) WHERE variable_id IS NOT NULL ORDER BY id, variable_id");
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let expression_id: i64 = row.get(0)?;
            let variable_id: i64 = row.get(1)?;
            let expression_index = index(expression_id, expressions.len(), table)?;
            let variable_index = index(variable_id, variables.len(), column)?;
            expressions[expression_index]
                .terms
                .push((variables[variable_index], coefficient));
        }
    }
    Ok(expressions)
}

pub fn create_multi_year_expressions(
    connection: &Connection,
    variables: &MultiYearVariables<'_>,
) -> Result<MultiYearExpressions, MultiYearError> {
    connection.execute_batch(include_str!("multi-year.sql"))?;
    let assets_compact = read_expressions(
        connection,
        "expr_available_asset_units_compact_vintage_method",
        "initial_units",
        variables.assets_investment,
        variables.assets_decommission,
        "var_investment_id",
        "var_decommission_indices",
        true,
    )?;
    let assets_aggregated = read_expressions(
        connection,
        "expr_available_asset_units_aggregated_vintage_method",
        "initial_units",
        variables.assets_investment,
        variables.assets_decommission,
        "var_investment_indices",
        "var_decommission_indices",
        false,
    )?;
    let energy_aggregated = read_expressions(
        connection,
        "expr_available_energy_units_aggregated_vintage_method",
        "initial_storage_units",
        variables.assets_investment_energy,
        variables.assets_decommission_energy,
        "var_energy_investment_indices",
        "var_energy_decommission_indices",
        false,
    )?;
    let flow_export_aggregated = read_expressions(
        connection,
        "expr_available_flow_units_aggregated_vintage_method",
        "initial_export_units",
        variables.flows_investment,
        variables.flows_decommission,
        "var_investment_indices",
        "var_decommission_indices",
        false,
    )?;
    let flow_import_aggregated = read_expressions(
        connection,
        "expr_available_flow_units_aggregated_vintage_method",
        "initial_import_units",
        variables.flows_investment,
        variables.flows_decommission,
        "var_investment_indices",
        "var_decommission_indices",
        false,
    )?;
    Ok(MultiYearExpressions {
        assets_compact,
        assets_aggregated,
        energy_aggregated,
        flow_export_aggregated,
        flow_import_aggregated,
    })
}
