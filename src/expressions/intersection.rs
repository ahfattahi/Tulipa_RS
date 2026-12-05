use crate::{matrix::VariableId, utils::quote_identifier};
use duckdb::Connection;
use std::{error::Error, io};

#[derive(Clone, Copy)]
pub enum AggregationStrategy {
    Sum,
    Mean,
    UniqueSum,
}

/// Intersect variables and constraints by asset, year, representative period
/// and inclusive time blocks, matching upstream's workspace aggregation.
pub fn grouped_variable_intersections(
    connection: &Connection,
    constraint_table: &str,
    variable_table: &str,
    variables: &[VariableId],
    strategy: AggregationStrategy,
) -> Result<Vec<Vec<(VariableId, f64)>>, Box<dyn Error>> {
    let constraint_table = quote_identifier(constraint_table);
    let variable_table = quote_identifier(variable_table);
    let count: usize = connection.query_row(
        &format!("SELECT count(*) FROM {constraint_table}"),
        [],
        |row| row.get(0),
    )?;
    let mut result = vec![Vec::new(); count];
    let mut statement = connection.prepare(&format!(
        "SELECT c.id,v.id,least(c.time_block_end,v.time_block_end)::BIGINT
            - greatest(c.time_block_start,v.time_block_start)::BIGINT + 1
         FROM {constraint_table} c JOIN {variable_table} v
            ON c.asset=v.asset AND c.milestone_year=v.milestone_year AND c.rep_period=v.rep_period
            AND c.time_block_start<=v.time_block_end AND v.time_block_start<=c.time_block_end
         ORDER BY c.id,v.id",
    ))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let constraint: usize = row.get(0)?;
        let variable: usize = row.get(1)?;
        let overlap: i64 = row.get(2)?;
        let terms = constraint
            .checked_sub(1)
            .and_then(|id| result.get_mut(id))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid intersection constraint index",
                )
            })?;
        let variable = variable
            .checked_sub(1)
            .and_then(|id| variables.get(id))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid intersection variable index",
                )
            })?;
        let coefficient = match strategy {
            AggregationStrategy::Sum => overlap as f64,
            AggregationStrategy::Mean | AggregationStrategy::UniqueSum => 1.0,
        };
        terms.push((*variable, coefficient));
    }
    Ok(result)
}
