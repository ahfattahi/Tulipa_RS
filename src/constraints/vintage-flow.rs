use std::fmt;

use duckdb::Connection;

use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};

#[derive(Debug)]
pub enum VintageFlowError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: &'static str, id: i64 },
    MissingVintageFlows(i64),
}

impl fmt::Display for VintageFlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
            Self::MissingVintageFlows(id) => write!(f, "constraint {id} has no vintage flows"),
        }
    }
}

impl std::error::Error for VintageFlowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}
impl From<duckdb::Error> for VintageFlowError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for VintageFlowError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

fn lookup(
    ids: &[VariableId],
    table: &'static str,
    id: i64,
) -> Result<VariableId, VintageFlowError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|index| ids.get(index))
        .copied()
        .ok_or(VintageFlowError::InvalidIndex { table, id })
}

pub fn add_vintage_flow_sum_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    vintage_flows: &[VariableId],
) -> Result<Vec<usize>, VintageFlowError> {
    let mut statement = connection.prepare(
        "SELECT c.id, c.from_asset, c.to_asset, c.milestone_year, c.rep_period,
                c.time_block_start, c.time_block_end, f.id, v.id
         FROM cons_vintage_flow_sum_compact_efficiencies_vintage_method c
         LEFT JOIN var_flow f ON c.from_asset = f.from_asset AND c.to_asset = f.to_asset
           AND c.milestone_year = f.milestone_year AND c.rep_period = f.rep_period
           AND c.time_block_start = f.time_block_start
         LEFT JOIN var_vintage_flow v ON c.from_asset = v.from_asset AND c.to_asset = v.to_asset
           AND c.milestone_year = v.milestone_year AND c.rep_period = v.rep_period
           AND c.time_block_start = v.time_block_start
         ORDER BY c.id, v.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending: Vec<(Constraint, Vec<(VariableId, f64)>)> = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let position = id
            .checked_sub(1)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n <= pending.len())
            .ok_or(VintageFlowError::InvalidIndex {
                table: "cons_vintage_flow_sum_compact_efficiencies_vintage_method",
                id,
            })?;
        if position == pending.len() {
            let from: String = row.get(1)?;
            let to: String = row.get(2)?;
            let year: i32 = row.get(3)?;
            let period: i32 = row.get(4)?;
            let start: i32 = row.get(5)?;
            let end: i32 = row.get(6)?;
            let flow_id: i64 = row.get(7)?;
            pending.push((Constraint {
                name: format!("vintage_flow_sum_compact_efficiencies_vintage_method[{from},{to},{year},{period},{start}:{end}]"),
                lower: 0.0, upper: 0.0,
            }, vec![(lookup(flows, "var_flow", flow_id)?, -1.0)]));
        }
        let vintage_id: Option<i64> = row.get(8)?;
        let vintage_id = vintage_id.ok_or(VintageFlowError::MissingVintageFlows(id))?;
        pending[position]
            .1
            .push((lookup(vintage_flows, "var_vintage_flow", vintage_id)?, 1.0));
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}
