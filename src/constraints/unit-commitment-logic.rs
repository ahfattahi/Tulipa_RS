use std::fmt;

use duckdb::Connection;

use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};

#[derive(Debug)]
pub enum UnitCommitmentLogicError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: &'static str, id: i64 },
}

impl fmt::Display for UnitCommitmentLogicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}

impl std::error::Error for UnitCommitmentLogicError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::InvalidIndex { .. } => None,
        }
    }
}

impl From<duckdb::Error> for UnitCommitmentLogicError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for UnitCommitmentLogicError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

fn get_variable(
    variables: &[VariableId],
    table: &'static str,
    id: i64,
) -> Result<VariableId, UnitCommitmentLogicError> {
    id.checked_sub(1)
        .and_then(|id| usize::try_from(id).ok())
        .and_then(|index| variables.get(index))
        .copied()
        .ok_or(UnitCommitmentLogicError::InvalidIndex { table, id })
}

pub fn add_uc_logic_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    units_on: &[VariableId],
    start_up: &[VariableId],
    shut_down: &[VariableId],
) -> Result<Vec<usize>, UnitCommitmentLogicError> {
    let mut statement = connection.prepare(
        "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                c.time_block_end, u.id, s.id, d.id
         FROM cons_unit_commitment_logic c
         LEFT JOIN var_units_on u ON u.asset = c.asset AND u.milestone_year = c.milestone_year
             AND u.rep_period = c.rep_period AND u.time_block_start = c.time_block_start
         LEFT JOIN var_start_up s ON s.asset = c.asset AND s.milestone_year = c.milestone_year
             AND s.rep_period = c.rep_period AND s.time_block_start = c.time_block_start
         LEFT JOIN var_shut_down d ON d.asset = c.asset AND d.milestone_year = c.milestone_year
             AND d.rep_period = c.rep_period AND d.time_block_start = c.time_block_start
         ORDER BY c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(UnitCommitmentLogicError::InvalidIndex {
                table: "cons_unit_commitment_logic",
                id,
            });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let (name, terms) = if start == 1 {
            (String::new(), Vec::new())
        } else {
            let current: i64 = row.get(6)?;
            let start_id: i64 = row.get(7)?;
            let stop_id: i64 = row.get(8)?;
            let previous =
                current
                    .checked_sub(1)
                    .ok_or(UnitCommitmentLogicError::InvalidIndex {
                        table: "var_units_on",
                        id: current,
                    })?;
            (
                format!("unit_commitment_logic[{asset},{year},{period},{start}:{end}]"),
                vec![
                    (get_variable(units_on, "var_units_on", current)?, 1.0),
                    (get_variable(units_on, "var_units_on", previous)?, -1.0),
                    (get_variable(start_up, "var_start_up", start_id)?, -1.0),
                    (get_variable(shut_down, "var_shut_down", stop_id)?, 1.0),
                ],
            )
        };
        pending.push((
            Constraint {
                name,
                lower: 0.0,
                upper: 0.0,
            },
            terms,
        ));
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}
