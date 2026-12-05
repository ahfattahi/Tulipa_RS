use std::fmt;

use duckdb::Connection;

use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};
use crate::model_preparation::{flow_expressions, FlowExpressionError, FlowExpressionMode};

#[derive(Debug)]
pub enum ConversionError {
    Database(duckdb::Error),
    FlowExpression(FlowExpressionError),
    Model(ModelError),
    InvalidIndex(i64),
}

impl fmt::Display for ConversionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::FlowExpression(error) => write!(f, "{error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex(id) => write!(f, "invalid cons_balance_conversion index {id}"),
        }
    }
}

impl std::error::Error for ConversionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::FlowExpression(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::InvalidIndex(_) => None,
        }
    }
}

impl From<duckdb::Error> for ConversionError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<FlowExpressionError> for ConversionError {
    fn from(error: FlowExpressionError) -> Self {
        Self::FlowExpression(error)
    }
}
impl From<ModelError> for ConversionError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub struct AffineTerms<'a> {
    pub constant: f64,
    pub terms: &'a [(VariableId, f64)],
}

pub struct ConversionIndex<'a> {
    pub asset: &'a str,
    pub milestone_year: i32,
    pub rep_period: i32,
    pub time_block_start: i32,
    pub time_block_end: i32,
    pub conversion_efficiency: f64,
}

pub fn add_conversion_constraint(
    model: &mut ModelBuilder,
    index: &ConversionIndex<'_>,
    incoming: &AffineTerms<'_>,
    outgoing: &AffineTerms<'_>,
) -> Result<usize, ModelError> {
    if !index.conversion_efficiency.is_finite()
        || !incoming.constant.is_finite()
        || !outgoing.constant.is_finite()
    {
        return Err(ModelError::NonFiniteCoefficient);
    }

    let rhs = outgoing.constant - index.conversion_efficiency * incoming.constant;
    if !rhs.is_finite() {
        return Err(ModelError::NonFiniteCoefficient);
    }
    let terms = incoming
        .terms
        .iter()
        .map(|&(variable, coefficient)| (variable, index.conversion_efficiency * coefficient))
        .chain(
            outgoing
                .terms
                .iter()
                .map(|&(variable, coefficient)| (variable, -coefficient)),
        )
        .collect::<Vec<_>>();
    model.add_constraint(
        Constraint {
            name: format!(
                "conversion_balance[{},{},{},{}:{}]",
                index.asset,
                index.milestone_year,
                index.rep_period,
                index.time_block_start,
                index.time_block_end
            ),
            lower: rhs,
            upper: rhs,
        },
        &terms,
    )
}

pub fn add_conversion_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
) -> Result<Vec<usize>, ConversionError> {
    let mut statement = connection.prepare(
        "SELECT cons.id, cons.asset, cons.milestone_year, cons.rep_period,
                cons.time_block_start, cons.time_block_end, commission.conversion_efficiency
         FROM cons_balance_conversion AS cons
         LEFT JOIN asset_commission AS commission
           ON cons.asset = commission.asset AND cons.milestone_year = commission.commission_year
         ORDER BY cons.id",
    )?;
    let mut rows = statement.query([])?;
    let mut indices = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(indices.len() + 1) {
            return Err(ConversionError::InvalidIndex(id));
        }
        indices.push((
            row.get::<_, String>(1)?,
            row.get::<_, i32>(2)?,
            row.get::<_, i32>(3)?,
            row.get::<_, i32>(4)?,
            row.get::<_, i32>(5)?,
            row.get::<_, f64>(6)?,
        ));
    }
    let expressions = flow_expressions(
        connection,
        indices.len(),
        flows,
        FlowExpressionMode::Conversion,
    )?;
    indices
        .into_iter()
        .enumerate()
        .map(|(i, (asset, year, period, start, end, efficiency))| {
            add_conversion_constraint(
                model,
                &ConversionIndex {
                    asset: &asset,
                    milestone_year: year,
                    rep_period: period,
                    time_block_start: start,
                    time_block_end: end,
                    conversion_efficiency: efficiency,
                },
                &AffineTerms {
                    constant: 0.0,
                    terms: &expressions.incoming[i],
                },
                &AffineTerms {
                    constant: 0.0,
                    terms: &expressions.outgoing[i],
                },
            )
            .map_err(ConversionError::from)
        })
        .collect()
}
