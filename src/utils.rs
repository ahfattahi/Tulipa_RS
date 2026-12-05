use std::collections::HashMap;
use std::fmt;

use duckdb::{params, Connection};

pub(crate) fn quote_identifier(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

pub fn check_if_table_exists(connection: &Connection, table_name: &str) -> duckdb::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_name = ?)",
        params![table_name],
        |row| row.get(0),
    )
}

#[derive(Debug)]
pub enum GroupTableError {
    EmptyGroupColumns,
    EmptyAggregateColumns,
    Database(duckdb::Error),
}

impl fmt::Display for GroupTableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyGroupColumns => write!(f, "`group_by_columns` cannot be empty"),
            Self::EmptyAggregateColumns => write!(f, "`array_agg_columns` cannot be empty"),
            Self::Database(error) => write!(f, "database error: {error}"),
        }
    }
}

impl std::error::Error for GroupTableError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            _ => None,
        }
    }
}

impl From<duckdb::Error> for GroupTableError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

pub fn create_group_table_if_not_exist(
    connection: &Connection,
    table_name: &str,
    grouped_table_name: &str,
    group_by_columns: &[&str],
    array_agg_columns: &[&str],
    rename_columns: &HashMap<String, String>,
    order_agg_by: &str,
) -> Result<(), GroupTableError> {
    if check_if_table_exists(connection, grouped_table_name)? {
        return Ok(());
    }
    if group_by_columns.is_empty() {
        return Err(GroupTableError::EmptyGroupColumns);
    }
    if array_agg_columns.is_empty() {
        return Err(GroupTableError::EmptyAggregateColumns);
    }

    let group_by = group_by_columns
        .iter()
        .map(|column| format!("t.{}", quote_identifier(column)))
        .collect::<Vec<_>>();
    let mut selections = group_by_columns
        .iter()
        .zip(&group_by)
        .map(|(column, expression)| match rename_columns.get(*column) {
            Some(name) => format!("{expression} AS {}", quote_identifier(name)),
            None => expression.clone(),
        })
        .collect::<Vec<_>>();
    selections.extend(array_agg_columns.iter().map(|column| {
        format!(
            "ARRAY_AGG(t.{} ORDER BY t.{}) AS {}",
            quote_identifier(column),
            quote_identifier(order_agg_by),
            quote_identifier(column)
        )
    }));
    connection.execute_batch(&format!(
        "CREATE TEMP TABLE {} AS SELECT {} FROM {} AS t GROUP BY {}",
        quote_identifier(grouped_table_name),
        selections.join(", "),
        quote_identifier(table_name),
        group_by.join(", ")
    ))?;
    Ok(())
}
