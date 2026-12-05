use std::fmt;

use duckdb::Connection;

use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};
use crate::model_preparation::{highest_resolution_flow_terms, FlowExpressionError};

#[derive(Debug)]
pub enum MinimumOutputError {
    Database(duckdb::Error),
    Model(ModelError),
    FlowExpression(FlowExpressionError),
    InvalidIndex { table: &'static str, id: i64 },
}

impl fmt::Display for MinimumOutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::FlowExpression(error) => write!(f, "{error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}

impl std::error::Error for MinimumOutputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::FlowExpression(error) => Some(error),
            Self::InvalidIndex { .. } => None,
        }
    }
}

impl From<duckdb::Error> for MinimumOutputError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for MinimumOutputError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}
impl From<FlowExpressionError> for MinimumOutputError {
    fn from(error: FlowExpressionError) -> Self {
        Self::FlowExpression(error)
    }
}

fn index(id: i64, length: usize, table: &'static str) -> Result<usize, MinimumOutputError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < length)
        .ok_or(MinimumOutputError::InvalidIndex { table, id })
}

pub fn add_min_output_flow_without_unit_commitment_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    aggregated: &[AffineExpression],
    compact: &[AffineExpression],
) -> Result<Vec<usize>, MinimumOutputError> {
    let mut result = Vec::new();
    for (table, available_table, availability, compact_method) in [
        (
            "cons_min_output_flow_without_unit_commitment_aggregated_vintage_method",
            "expr_available_asset_units_aggregated_vintage_method",
            aggregated,
            false,
        ),
        (
            "cons_min_output_flow_without_unit_commitment_compact_vintage_method",
            "expr_available_asset_units_compact_vintage_method",
            compact,
            true,
        ),
    ] {
        let query = format!(
            "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                    c.time_block_end, a.capacity, a.min_operating_point
             FROM {table} c LEFT JOIN asset a ON c.asset = a.asset ORDER BY c.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut pending = Vec::new();
        let mut factors = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if usize::try_from(id).ok() != Some(pending.len() + 1) {
                return Err(MinimumOutputError::InvalidIndex { table, id });
            }
            let asset: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let period: i32 = row.get(3)?;
            let start: i32 = row.get(4)?;
            let end: i32 = row.get(5)?;
            let capacity: f64 = row.get(6)?;
            let operating_point: f64 = row.get(7)?;
            let factor = capacity * operating_point;
            if !factor.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            pending.push((
                Constraint {
                    name: format!(
                        "{}[{asset},{year},{period},{start}:{end}]",
                        &table["cons_".len()..]
                    ),
                    lower: 0.0,
                    upper: f64::INFINITY,
                },
                Vec::new(),
            ));
            factors.push(factor);
        }
        let query = format!(
            "SELECT c.id, e.id FROM {table} c LEFT JOIN {available_table} e
               ON c.asset = e.asset AND c.milestone_year = e.milestone_year ORDER BY c.id, e.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut counts = vec![0; pending.len()];
        while let Some(row) = rows.next()? {
            let row_id: i64 = row.get(0)?;
            let available_id: i64 = row.get(1)?;
            let row_index = index(row_id, pending.len(), table)?;
            counts[row_index] += 1;
            let expr = &availability[index(available_id, availability.len(), available_table)?];
            let factor = factors[row_index];
            pending[row_index].0.lower += factor * expr.constant;
            pending[row_index].1.extend(
                expr.terms
                    .iter()
                    .map(|&(variable, coefficient)| (variable, -factor * coefficient)),
            );
        }
        if !compact_method && counts.iter().any(|&count| count != 1) {
            return Err(MinimumOutputError::InvalidIndex {
                table: available_table,
                id: -1,
            });
        }
        let flow_terms = highest_resolution_flow_terms(
            connection,
            table,
            "var_flow",
            flows,
            pending.len(),
            "from_asset",
            false,
        )?;
        for ((_, terms), flow_terms) in pending.iter_mut().zip(flow_terms) {
            terms.extend(flow_terms);
        }
        for (row, terms) in pending {
            result.push(model.add_constraint(row, &terms)?);
        }
    }
    Ok(result)
}
