use std::fmt;

use duckdb::Connection;

use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};

#[derive(Debug)]
pub enum AvailableUnitsError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: &'static str, id: i64 },
}

impl fmt::Display for AvailableUnitsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}
impl std::error::Error for AvailableUnitsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}
impl From<duckdb::Error> for AvailableUnitsError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for AvailableUnitsError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

type PendingConstraint = (String, f64, Vec<(VariableId, f64)>);

fn prepare_constraints(
    connection: &Connection,
    table: &'static str,
    aggregated: &[AffineExpression],
    compact: &[AffineExpression],
) -> Result<Vec<PendingConstraint>, AvailableUnitsError> {
    let query = format!("SELECT id, asset, milestone_year, rhs FROM {table} ORDER BY id");
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(result.len() + 1) {
            return Err(AvailableUnitsError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let rhs: f64 = row.get(3)?;
        if !rhs.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        result.push((
            format!("{}[{asset},{year}]", &table["cons_".len()..]),
            rhs,
            Vec::new(),
        ));
    }
    for (expression_table, expressions) in [
        (
            "expr_available_asset_units_aggregated_vintage_method",
            aggregated,
        ),
        ("expr_available_asset_units_compact_vintage_method", compact),
    ] {
        let query = format!("SELECT c.id, e.id FROM {table} c JOIN {expression_table} e ON c.asset = e.asset AND c.milestone_year = e.milestone_year ORDER BY c.id, e.id");
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let cons_id: i64 = row.get(0)?;
            let expr_id: i64 = row.get(1)?;
            let index = cons_id
                .checked_sub(1)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n < result.len())
                .ok_or(AvailableUnitsError::InvalidIndex { table, id: cons_id })?;
            let expression = expr_id
                .checked_sub(1)
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|n| expressions.get(n))
                .ok_or(AvailableUnitsError::InvalidIndex {
                    table: expression_table,
                    id: expr_id,
                })?;
            result[index].1 -= expression.constant;
            if !result[index].1.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            result[index].2.extend_from_slice(&expression.terms);
        }
    }
    Ok(result)
}

pub fn add_available_asset_units_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    aggregated: &[AffineExpression],
    compact: &[AffineExpression],
) -> Result<(Vec<usize>, Vec<usize>), AvailableUnitsError> {
    let maximum = prepare_constraints(
        connection,
        "cons_max_available_asset_units",
        aggregated,
        compact,
    )?;
    let minimum = prepare_constraints(
        connection,
        "cons_min_available_asset_units",
        aggregated,
        compact,
    )?;
    let maximum = maximum
        .into_iter()
        .map(|(name, rhs, terms)| {
            model
                .add_constraint(
                    Constraint {
                        name,
                        lower: f64::NEG_INFINITY,
                        upper: rhs,
                    },
                    &terms,
                )
                .map_err(AvailableUnitsError::from)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let minimum = minimum
        .into_iter()
        .map(|(name, rhs, terms)| {
            model
                .add_constraint(
                    Constraint {
                        name,
                        lower: rhs,
                        upper: f64::INFINITY,
                    },
                    &terms,
                )
                .map_err(AvailableUnitsError::from)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((maximum, minimum))
}
