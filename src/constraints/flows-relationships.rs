use std::fmt;

use duckdb::Connection;

use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};

#[derive(Debug)]
pub enum FlowRelationshipError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: &'static str, id: i64 },
    MissingFlow { constraint: usize, side: usize },
}

impl fmt::Display for FlowRelationshipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
            Self::MissingFlow { constraint, side } => {
                write!(
                    f,
                    "flow relationship {constraint} has no matching flow on side {side}"
                )
            }
        }
    }
}
impl std::error::Error for FlowRelationshipError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}
impl From<duckdb::Error> for FlowRelationshipError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for FlowRelationshipError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub fn add_flows_relationships_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
) -> Result<Vec<usize>, FlowRelationshipError> {
    let mut statement = connection.prepare(
        "SELECT id, asset, milestone_year, rep_period, time_block_start, time_block_end,
                sense, constant, ratio
         FROM cons_flows_relationships ORDER BY id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    let mut ratios = Vec::new();
    let mut matched = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(FlowRelationshipError::InvalidIndex {
                table: "cons_flows_relationships",
                id,
            });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let sense: String = row.get(6)?;
        let constant: f64 = row.get(7)?;
        let ratio: f64 = row.get(8)?;
        if !constant.is_finite() || !ratio.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        let (lower, upper) = match sense.as_str() {
            "==" => (constant, constant),
            ">=" => (constant, f64::INFINITY),
            _ => (f64::NEG_INFINITY, constant),
        };
        pending.push((
            Constraint {
                name: format!("flows_relationships[{asset}, {year}, {period}, {start}:{end}]"),
                lower,
                upper,
            },
            Vec::new(),
        ));
        ratios.push(ratio);
        matched.push([false; 2]);
    }
    for (from, to, side) in [
        ("flow_1_from_asset", "flow_1_to_asset", 0),
        ("flow_2_from_asset", "flow_2_to_asset", 1),
    ] {
        let query = format!(
            "SELECT c.id, f.id, LEAST(c.time_block_end, f.time_block_end)
                - GREATEST(c.time_block_start, f.time_block_start) + 1
             FROM cons_flows_relationships c
             JOIN var_flow f ON c.{from} = f.from_asset AND c.{to} = f.to_asset
                AND c.milestone_year = f.milestone_year AND c.rep_period = f.rep_period
                AND f.time_block_start <= c.time_block_end AND f.time_block_end >= c.time_block_start
             ORDER BY c.id, f.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let index = id
                .checked_sub(1)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n < pending.len())
                .ok_or(FlowRelationshipError::InvalidIndex {
                    table: "cons_flows_relationships",
                    id,
                })?;
            let flow_id: i64 = row.get(1)?;
            let variable = flow_id
                .checked_sub(1)
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|n| flows.get(n))
                .copied()
                .ok_or(FlowRelationshipError::InvalidIndex {
                    table: "var_flow",
                    id: flow_id,
                })?;
            let duration: i64 = row.get(2)?;
            let coefficient = duration as f64 * if side == 1 { -ratios[index] } else { 1.0 };
            pending[index].1.push((variable, coefficient));
            matched[index][side] = true;
        }
    }
    for (index, sides) in matched.iter().enumerate() {
        for (side, is_matched) in sides.iter().enumerate() {
            if !is_matched {
                return Err(FlowRelationshipError::MissingFlow {
                    constraint: index + 1,
                    side: side + 1,
                });
            }
        }
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}
