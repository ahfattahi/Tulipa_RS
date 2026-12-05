use std::fmt;

use duckdb::Connection;

use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};

#[derive(Debug)]
pub enum UpTimeError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex { table: &'static str, id: i64 },
}

impl fmt::Display for UpTimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}

impl std::error::Error for UpTimeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::InvalidIndex { .. } => None,
        }
    }
}

impl From<duckdb::Error> for UpTimeError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ModelError> for UpTimeError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub(crate) fn index(id: i64, length: usize, table: &'static str) -> Result<usize, UpTimeError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < length)
        .ok_or(UpTimeError::InvalidIndex { table, id })
}

pub fn add_minimum_up_time_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    units_on: &[VariableId],
    start_up: &[VariableId],
) -> Result<Vec<usize>, UpTimeError> {
    add_up_time_constraints(connection, model, units_on, start_up, false)
}

pub(crate) fn add_up_time_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    units_on: &[VariableId],
    start_up: &[VariableId],
    maximum: bool,
) -> Result<Vec<usize>, UpTimeError> {
    let (table, name, field) = if maximum {
        ("cons_maximum_up_time", "maximum_up_time", "maximum_up_time")
    } else {
        ("cons_minimum_up_time", "minimum_up_time", "minimum_up_time")
    };
    let rows = read_commitment_windows(connection, table, field, "var_start_up")?;
    let mut pending = Vec::new();
    for row in rows {
        let units = units_on[index(row.units_id, units_on.len(), "var_units_on")?];
        let first = index(row.first, start_up.len(), "var_start_up")?;
        let last = index(row.last, start_up.len(), "var_start_up")?;
        let sign = if maximum { 1.0 } else { -1.0 };
        let mut terms = vec![(units, sign)];
        if first <= last {
            terms.extend(
                start_up[first..=last]
                    .iter()
                    .map(|&variable| (variable, -sign)),
            );
        }
        pending.push((
            Constraint {
                name: format!(
                    "{name}[{},{},{},{}:{}]",
                    row.asset, row.year, row.period, row.start, row.end
                ),
                lower: f64::NEG_INFINITY,
                upper: 0.0,
            },
            terms,
        ));
    }
    pending
        .into_iter()
        .map(|(row, terms)| model.add_constraint(row, &terms).map_err(Into::into))
        .collect()
}

pub(crate) struct CommitmentWindow {
    pub asset: String,
    pub year: i32,
    pub period: i32,
    pub start: i32,
    pub end: i32,
    pub units_id: i64,
    pub first: i64,
    pub last: i64,
}

pub(crate) fn read_commitment_windows(
    connection: &Connection,
    table: &'static str,
    field: &'static str,
    event_table: &'static str,
) -> Result<Vec<CommitmentWindow>, UpTimeError> {
    let query = format!(
        "WITH cons_with_lower_bound AS (
             SELECT c.*, c.time_block_start - CAST(CEIL(a.{field}::DOUBLE / r.resolution::DOUBLE) AS INTEGER) + 1 AS lower_bound
             FROM {table} c LEFT JOIN asset a ON a.asset = c.asset
             LEFT JOIN rep_periods_data r ON r.milestone_year = c.milestone_year AND r.rep_period = c.rep_period
         )
         SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                ANY_VALUE(c.time_block_end), ANY_VALUE(u.id),
                ARG_MIN(s.id, s.time_block_start) FILTER (WHERE s.time_block_start >= c.lower_bound),
                ANY_VALUE(s.id) FILTER (WHERE s.time_block_start = c.time_block_start)
         FROM cons_with_lower_bound c
         JOIN {event_table} s ON s.asset = c.asset AND s.milestone_year = c.milestone_year AND s.rep_period = c.rep_period
         JOIN var_units_on u ON u.asset = c.asset AND u.milestone_year = c.milestone_year
             AND u.rep_period = c.rep_period AND u.time_block_start = c.time_block_start
         GROUP BY c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start ORDER BY c.id"
    );
    let expected: i64 =
        connection.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })?;
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(result.len() + 1) {
            return Err(UpTimeError::InvalidIndex { table, id });
        }
        result.push(CommitmentWindow {
            asset: row.get(1)?,
            year: row.get(2)?,
            period: row.get(3)?,
            start: row.get(4)?,
            end: row.get(5)?,
            units_id: row.get(6)?,
            first: row.get(7)?,
            last: row.get(8)?,
        });
    }
    if usize::try_from(expected).ok() != Some(result.len()) {
        return Err(UpTimeError::InvalidIndex {
            table,
            id: result.len() as i64 + 1,
        });
    }
    Ok(result)
}
