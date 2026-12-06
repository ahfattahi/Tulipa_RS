//! Port of `src/data-validation.jl` of TulipaClustering.jl 0.5.3.

use duckdb::Connection;

use crate::cluster::symbol_list;
use crate::error::{Error, Result};
use crate::profiles_table_layout::ProfilesTableLayout;
use crate::table::DataTable;

/// Options of [`validate_data`] (Julia keyword arguments of `validate_data!`).
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationOptions<'a> {
    pub input_database_schema: &'a str,
    /// Name of the profiles table (Julia `table_names["profiles"]`).
    pub profiles_table_name: &'a str,
    pub layout: &'a ProfilesTableLayout,
    pub initial_representatives: &'a DataTable,
    pub fail_fast: bool,
}

/// Validates the input data; returns [`Error::DataValidation`] with all issues found.
pub fn validate_data(connection: &Connection, options: &ValidationOptions<'_>) -> Result<()> {
    let mut error_messages = validate_required_tables_and_columns(
        connection,
        options.input_database_schema,
        options.profiles_table_name,
        options.layout,
        options.initial_representatives,
    )?;
    if !(options.fail_fast && !error_messages.is_empty()) {
        error_messages.extend(validate_layout(options.layout));
    }
    if error_messages.is_empty() {
        Ok(())
    } else {
        Err(Error::DataValidation(error_messages))
    }
}

fn sql_string(s: &str) -> String {
    s.replace('\'', "''")
}

/// Checks that the profiles table and its required columns exist and that the
/// initial representatives have the same columns plus the period column.
pub fn validate_required_tables_and_columns(
    connection: &Connection,
    input_database_schema: &str,
    table_name: &str,
    layout: &ProfilesTableLayout,
    initial_representatives: &DataTable,
) -> Result<Vec<String>> {
    let mut error_messages = Vec::new();
    let schema_addendum = if input_database_schema.is_empty() {
        String::new()
    } else {
        format!("AND schema_name = '{}'", sql_string(input_database_schema))
    };
    let mut stmt = connection.prepare(&format!(
        "SELECT column_name FROM duckdb_columns() WHERE table_name = '{}' {schema_addendum}",
        sql_string(table_name)
    ))?;
    let columns_from_connection: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<_, _>>()?;
    if columns_from_connection.is_empty() {
        let count: i64 = connection.query_row(
            &format!(
                "SELECT COUNT(table_name) AS count FROM duckdb_tables() WHERE table_name = '{}' AND schema_name = '{}'",
                sql_string(table_name),
                sql_string(input_database_schema)
            ),
            [],
            |row| row.get(0),
        )?;
        if count != 1 {
            error_messages.push(format!(
                "Table '{table_name}' expected but not found in schema '{input_database_schema}'"
            ));
            return Ok(error_messages);
        }
    }
    for column in [
        &layout.year,
        &layout.profile_name,
        &layout.timestep,
        &layout.value,
    ] {
        if !columns_from_connection.contains(column) {
            error_messages.push(format!(
                "Column '{column}' is missing from table '{table_name}' in schema '{input_database_schema}'"
            ));
        }
    }
    if !initial_representatives.is_empty() {
        let mut required: Vec<&String> = Vec::new();
        for c in columns_from_connection
            .iter()
            .chain(std::iter::once(&layout.period))
        {
            if !required.contains(&c) {
                required.push(c);
            }
        }
        for column in required {
            if !initial_representatives.has_column(column) {
                error_messages.push(format!(
                    "Column '{column}' is missing from the initial representatives DataFrame. Hint! It must have the same columns as the '{table_name}' table plus the '{}' column.",
                    layout.period
                ));
            }
        }
    }
    Ok(error_messages)
}

/// Checks that grouping / cross-by columns are layout fields and disjoint.
pub fn validate_layout(layout: &ProfilesTableLayout) -> Vec<String> {
    let mut error_messages = Vec::new();
    let fields = layout.field_values();
    for col in &layout.cols_to_groupby {
        if !fields.contains(&col.as_str()) {
            error_messages.push(format!(
                "Column '{col}' in 'cols_to_groupby' is not defined in the layout"
            ));
        }
    }
    for col in &layout.cols_to_crossby {
        if !fields.contains(&col.as_str()) {
            error_messages.push(format!(
                "Column '{col}' in 'cols_to_crossby' is not defined in the layout"
            ));
        }
    }
    let mut intersecting: Vec<String> = Vec::new();
    for col in &layout.cols_to_groupby {
        if layout.cols_to_crossby.contains(col) && !intersecting.contains(col) {
            intersecting.push(col.clone());
        }
    }
    if !intersecting.is_empty() {
        error_messages.push(format!(
            "Columns {} are present in both 'cols_to_groupby' and 'cols_to_crossby'. These should be disjoint.",
            symbol_list(&intersecting)
        ));
    }
    error_messages
}
