use std::fmt;

use duckdb::Connection;

use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};

#[derive(Debug)]
pub enum InvestmentGroupError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: &'static str, id: i64 },
}
impl fmt::Display for InvestmentGroupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}
impl std::error::Error for InvestmentGroupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}
impl From<duckdb::Error> for InvestmentGroupError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for InvestmentGroupError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

fn index(id: i64, length: usize, table: &'static str) -> Result<usize, InvestmentGroupError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < length)
        .ok_or(InvestmentGroupError::InvalidIndex { table, id })
}

pub fn add_investment_group_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    investment: &[VariableId],
    aggregated: &[AffineExpression],
    compact: &[AffineExpression],
) -> Result<Vec<usize>, InvestmentGroupError> {
    let mut statement = connection.prepare(
        "SELECT id, name, milestone_year, invest_method, constraint_sense, rhs
         FROM cons_group_investment ORDER BY id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    let mut senses = Vec::new();
    let mut methods = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(InvestmentGroupError::InvalidIndex {
                table: "cons_group_investment",
                id,
            });
        }
        let name: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let method: String = row.get(3)?;
        let sense: String = row.get(4)?;
        let rhs: f64 = row.get(5)?;
        if !rhs.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        pending.push((format!("investment_group[{name},{year}]"), rhs, Vec::new()));
        senses.push(sense);
        methods.push(method);
    }
    for (table, is_investment, expression_set) in [
        ("var_assets_investment", true, &[][..]),
        (
            "expr_available_asset_units_aggregated_vintage_method",
            false,
            aggregated,
        ),
        (
            "expr_available_asset_units_compact_vintage_method",
            false,
            compact,
        ),
    ] {
        let method = if is_investment {
            "use_only_investment_units"
        } else {
            "use_available_units"
        };
        let query = format!(
            "SELECT c.id, item.id, m.coefficient
             FROM cons_group_investment c
             JOIN investment_group_asset g ON c.name = g.name AND c.milestone_year = g.milestone_year
                AND g.invest_method = '{method}'
             JOIN investment_group_asset_membership m ON g.name = m.group_name AND g.milestone_year = m.milestone_year
             JOIN {table} item ON m.asset = item.asset AND g.milestone_year = item.milestone_year
             ORDER BY c.id, m.asset, item.id");
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let row_index = index(id, pending.len(), "cons_group_investment")?;
            if (methods[row_index] == "use_only_investment_units") != is_investment {
                continue;
            }
            let item_id: i64 = row.get(1)?;
            let coefficient: f64 = row.get(2)?;
            if !coefficient.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            if is_investment {
                let i = index(item_id, investment.len(), table)?;
                pending[row_index].2.push((investment[i], coefficient));
            } else {
                let i = index(item_id, expression_set.len(), table)?;
                let expression = &expression_set[i];
                pending[row_index].1 -= coefficient * expression.constant;
                if !pending[row_index].1.is_finite() {
                    return Err(ModelError::NonFiniteCoefficient.into());
                }
                pending[row_index].2.extend(
                    expression
                        .terms
                        .iter()
                        .map(|&(variable, value)| (variable, coefficient * value)),
                );
            }
        }
    }
    pending
        .into_iter()
        .zip(senses)
        .map(|((name, rhs, terms), sense)| {
            let (lower, upper) = match sense.as_str() {
                "==" => (rhs, rhs),
                ">=" => (rhs, f64::INFINITY),
                _ => (f64::NEG_INFINITY, rhs),
            };
            model
                .add_constraint(Constraint { name, lower, upper }, &terms)
                .map_err(Into::into)
        })
        .collect()
}
