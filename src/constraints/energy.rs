use std::fmt;

use duckdb::Connection;

use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};
use crate::model_preparation::{ProfileError, RepPeriodProfiles};

#[derive(Debug)]
pub enum EnergyError {
    Database(duckdb::Error),
    Model(ModelError),
    Profile(ProfileError),
    InvalidIndex { table: &'static str, id: i64 },
}

impl fmt::Display for EnergyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::Profile(error) => write!(f, "{error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}

impl std::error::Error for EnergyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::Profile(error) => Some(error),
            Self::InvalidIndex { .. } => None,
        }
    }
}
impl From<duckdb::Error> for EnergyError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for EnergyError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}
impl From<ProfileError> for EnergyError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}
fn index(id: i64, length: usize, table: &'static str) -> Result<usize, EnergyError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < length)
        .ok_or(EnergyError::InvalidIndex { table, id })
}

pub fn add_energy_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
) -> Result<Vec<usize>, EnergyError> {
    let profiles = RepPeriodProfiles::load_timeframe(connection)?;
    let mut result = Vec::new();
    for (table, kind) in [
        ("cons_max_energy_inter_period", "max"),
        ("cons_min_energy_inter_period", "min"),
    ] {
        let query = format!(
            "SELECT c.id, c.asset, c.milestone_year, c.scenario, c.period_block_start, c.period_block_end,
                    m.{kind}_energy_timeframe_partition, p.profile_name
             FROM {table} c LEFT JOIN asset_milestone m ON c.asset = m.asset AND c.milestone_year = m.milestone_year
             LEFT JOIN assets_timeframe_profiles p ON c.asset = p.asset AND c.milestone_year = p.milestone_year
               AND p.profile_type = '{kind}_energy'
             ORDER BY c.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if usize::try_from(id).ok() != Some(pending.len() + 1) {
                return Err(EnergyError::InvalidIndex { table, id });
            }
            let asset: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let scenario: i32 = row.get(3)?;
            let start: i32 = row.get(4)?;
            let end: i32 = row.get(5)?;
            let limit: f64 = row.get(6)?;
            let profile: Option<String> = row.get(7)?;
            let rhs = limit
                * profiles.sum_or_default(profile.as_deref(), year, scenario, start, end, 1.0)?;
            if !rhs.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            let (lower, upper) = if kind == "min" {
                (rhs, f64::INFINITY)
            } else {
                (f64::NEG_INFINITY, rhs)
            };
            pending.push((
                Constraint {
                    name: format!("{}[{asset},{year},{start}:{end}]", &table["cons_".len()..]),
                    lower,
                    upper,
                },
                Vec::new(),
            ));
        }
        let query = format!(
            "SELECT c.id, v.id, SUM(m.weight) * (v.time_block_end::BIGINT - v.time_block_start::BIGINT + 1)
             FROM {table} c
             JOIN rep_periods_mapping m ON c.milestone_year = m.milestone_year AND c.scenario = m.scenario
               AND m.period BETWEEN c.period_block_start AND c.period_block_end
             JOIN var_flow v ON c.asset = v.from_asset AND c.milestone_year = v.milestone_year AND m.rep_period = v.rep_period
             GROUP BY c.id, v.id, v.time_block_start, v.time_block_end ORDER BY c.id, v.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let cons_id: i64 = row.get(0)?;
            let flow_id: i64 = row.get(1)?;
            let coefficient: f64 = row.get(2)?;
            if !coefficient.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            let row_index = index(cons_id, pending.len(), table)?;
            let flow = flows[index(flow_id, flows.len(), "var_flow")?];
            pending[row_index].1.push((flow, coefficient));
        }
        for (row, terms) in pending {
            result.push(model.add_constraint(row, &terms)?);
        }
    }
    Ok(result)
}
