use std::fmt;

use duckdb::Connection;

use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};
use crate::model_preparation::{
    flow_expressions, FlowExpressionError, FlowExpressionMode, ProfileError, RepPeriodProfiles,
};

#[derive(Debug)]
pub enum ConsumerError {
    Database(duckdb::Error),
    FlowExpression(FlowExpressionError),
    Profile(ProfileError),
    Model(ModelError),
    InvalidIndex { table: &'static str, id: i64 },
}

impl fmt::Display for ConsumerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::FlowExpression(error) => write!(f, "{error}"),
            Self::Profile(error) => write!(f, "{error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}

impl std::error::Error for ConsumerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::FlowExpression(error) => Some(error),
            Self::Profile(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}

impl From<duckdb::Error> for ConsumerError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ModelError> for ConsumerError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<FlowExpressionError> for ConsumerError {
    fn from(error: FlowExpressionError) -> Self {
        Self::FlowExpression(error)
    }
}

impl From<ProfileError> for ConsumerError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}

fn index(id: i64, length: usize, table: &'static str) -> Result<usize, ConsumerError> {
    let position = id.checked_sub(1).and_then(|id| usize::try_from(id).ok());
    match position {
        Some(position) if position < length => Ok(position),
        _ => Err(ConsumerError::InvalidIndex { table, id }),
    }
}

pub fn add_consumer_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
) -> Result<Vec<usize>, ConsumerError> {
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut constraints = Vec::<(Constraint, Vec<(VariableId, f64)>)>::new();
    {
        let mut statement = connection.prepare(
            "WITH cte_loop AS (
                SELECT cons.id AS cons_id, var.id AS var_id
                FROM cons_balance_consumer AS cons LEFT JOIN var_flow AS var
                  ON cons.asset = var.from_asset AND cons.asset = var.to_asset
                 AND cons.milestone_year = var.milestone_year AND cons.rep_period = var.rep_period
                 AND cons.time_block_start = var.time_block_start AND cons.time_block_end = var.time_block_end
             )
             SELECT cons.id, cons.asset, cons.milestone_year, cons.rep_period,
                    cons.time_block_start, cons.time_block_end, asset.consumer_balance_sense,
                    asset_milestone.peak_demand, assets_profiles.profile_name, cte_loop.var_id
             FROM cons_balance_consumer AS cons
             LEFT JOIN asset ON cons.asset = asset.asset
             LEFT JOIN asset_milestone ON cons.asset = asset_milestone.asset
               AND cons.milestone_year = asset_milestone.milestone_year
             LEFT JOIN cte_loop ON cons.id = cte_loop.cons_id
             LEFT JOIN assets_profiles ON cons.asset = assets_profiles.asset
               AND cons.milestone_year = assets_profiles.commission_year
               AND assets_profiles.profile_type = 'demand'
             ORDER BY cons.id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if usize::try_from(id).ok() != Some(constraints.len() + 1) {
                return Err(ConsumerError::InvalidIndex {
                    table: "cons_balance_consumer",
                    id,
                });
            }
            let asset: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let period: i32 = row.get(3)?;
            let start: i32 = row.get(4)?;
            let end: i32 = row.get(5)?;
            let sense: String = row.get(6)?;
            let peak: f64 = row.get(7)?;
            let profile: Option<String> = row.get(8)?;
            let loop_id: Option<i64> = row.get(9)?;
            let mut terms = Vec::new();
            let demand = if let Some(loop_id) = loop_id {
                terms.push((flows[index(loop_id, flows.len(), "var_flow")?], -peak));
                0.0
            } else {
                profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)? * peak
            };
            if !demand.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            let (lower, upper) = match sense.as_str() {
                "==" => (demand, demand),
                ">=" => (demand, f64::INFINITY),
                _ => (f64::NEG_INFINITY, demand),
            };
            constraints.push((
                Constraint {
                    name: format!("consumer_balance[{asset},{year},{period},{start}:{end}]"),
                    lower,
                    upper,
                },
                terms,
            ));
        }
    }
    let expressions = flow_expressions(
        connection,
        constraints.len(),
        flows,
        FlowExpressionMode::Consumer,
    )?;
    for (i, (_, terms)) in constraints.iter_mut().enumerate() {
        terms.extend_from_slice(&expressions.incoming[i]);
        terms.extend(
            expressions.outgoing[i]
                .iter()
                .map(|&(variable, coefficient)| (variable, -coefficient)),
        );
    }
    constraints
        .into_iter()
        .map(|(constraint, terms)| {
            model
                .add_constraint(constraint, &terms)
                .map_err(ConsumerError::from)
        })
        .collect()
}
