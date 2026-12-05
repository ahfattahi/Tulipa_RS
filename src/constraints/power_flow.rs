use std::fmt;

use duckdb::Connection;

use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};

#[derive(Debug)]
pub enum PowerFlowError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: &'static str, id: i64 },
    ExpectedOneParameterRow,
}

impl fmt::Display for PowerFlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
            Self::ExpectedOneParameterRow => {
                write!(f, "model_parameters must contain exactly one row")
            }
        }
    }
}

impl std::error::Error for PowerFlowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}
impl From<duckdb::Error> for PowerFlowError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for PowerFlowError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

fn lookup(
    variables: &[VariableId],
    table: &'static str,
    id: i64,
) -> Result<VariableId, PowerFlowError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| variables.get(n))
        .copied()
        .ok_or(PowerFlowError::InvalidIndex { table, id })
}

pub fn add_dc_power_flow_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    angles: &[VariableId],
) -> Result<Vec<usize>, PowerFlowError> {
    let base = {
        let mut statement = connection.prepare("SELECT power_system_base FROM model_parameters")?;
        let mut rows = statement.query([])?;
        let base: f64 = rows
            .next()?
            .ok_or(PowerFlowError::ExpectedOneParameterRow)?
            .get(0)?;
        if rows.next()?.is_some() {
            return Err(PowerFlowError::ExpectedOneParameterRow);
        }
        base
    };
    if !base.is_finite() {
        return Err(ModelError::NonFiniteCoefficient.into());
    }
    let mut statement = connection.prepare(
        "SELECT c.id, c.from_asset, c.to_asset, c.milestone_year, c.rep_period,
                c.time_block_start, c.time_block_end, f.id, af.id, angle_to.id, fm.reactance
         FROM cons_dc_power_flow c
         LEFT JOIN var_flow f ON c.from_asset = f.from_asset AND c.to_asset = f.to_asset
            AND c.milestone_year = f.milestone_year AND c.rep_period = f.rep_period
            AND c.time_block_start >= f.time_block_start AND c.time_block_end <= f.time_block_end
         LEFT JOIN var_electricity_angle af ON c.from_asset = af.asset
            AND c.milestone_year = af.milestone_year AND c.rep_period = af.rep_period
            AND c.time_block_start >= af.time_block_start AND c.time_block_end <= af.time_block_end
         LEFT JOIN var_electricity_angle angle_to ON c.to_asset = angle_to.asset
            AND c.milestone_year = angle_to.milestone_year AND c.rep_period = angle_to.rep_period
            AND c.time_block_start >= angle_to.time_block_start AND c.time_block_end <= angle_to.time_block_end
         LEFT JOIN flow_milestone fm ON c.from_asset = fm.from_asset AND c.to_asset = fm.to_asset
            AND c.milestone_year = fm.milestone_year
         ORDER BY c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(PowerFlowError::InvalidIndex {
                table: "cons_dc_power_flow",
                id,
            });
        }
        let from: String = row.get(1)?;
        let to: String = row.get(2)?;
        let year: i32 = row.get(3)?;
        let period: i32 = row.get(4)?;
        let start: i32 = row.get(5)?;
        let end: i32 = row.get(6)?;
        let flow = lookup(flows, "var_flow", row.get(7)?)?;
        let from_angle = lookup(angles, "var_electricity_angle", row.get(8)?)?;
        let to_angle = lookup(angles, "var_electricity_angle", row.get(9)?)?;
        let reactance: f64 = row.get(10)?;
        pending.push((
            Constraint {
                name: format!("dc_power_flow[{from},{to},{year},{period},{start}:{end}]"),
                lower: 0.0,
                upper: 0.0,
            },
            vec![(flow, reactance), (from_angle, -base), (to_angle, base)],
        ));
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}
