use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use duckdb::{params, Connection};
use serde_json::Value;

use crate::input_schemas::{schema, schema_per_table_name, Schema, SchemaError};
use crate::utils::{check_if_table_exists, quote_identifier};

#[derive(Debug)]
pub enum IoError {
    Schema(SchemaError),
    UnknownTable(String),
    Database(duckdb::Error),
    FileSystem(std::io::Error),
    NonUnicodePath(PathBuf),
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Schema(error) => write!(f, "{error}"),
            Self::UnknownTable(name) => write!(f, "no implicit schema for table named {name}"),
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::FileSystem(error) => write!(f, "filesystem error: {error}"),
            Self::NonUnicodePath(path) => {
                write!(f, "path is not valid Unicode: {}", path.display())
            }
        }
    }
}

impl std::error::Error for IoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Schema(error) => Some(error),
            Self::Database(error) => Some(error),
            Self::FileSystem(error) => Some(error),
            Self::UnknownTable(_) | Self::NonUnicodePath(_) => None,
        }
    }
}

impl From<SchemaError> for IoError {
    fn from(error: SchemaError) -> Self {
        Self::Schema(error)
    }
}

impl From<duckdb::Error> for IoError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<std::io::Error> for IoError {
    fn from(error: std::io::Error) -> Self {
        Self::FileSystem(error)
    }
}

pub fn get_schema(table_name: &str) -> Result<Schema, IoError> {
    let schemas = schema_per_table_name(&schema()?)?;
    match schemas.get(table_name) {
        Some(Value::Object(columns)) => Ok(columns.clone()),
        Some(_) => Err(IoError::Schema(SchemaError::Invalid(format!(
            "{table_name} is not a table"
        )))),
        None => Err(IoError::UnknownTable(table_name.to_owned())),
    }
}

pub fn create_empty_unless_exists(
    connection: &Connection,
    table_name: &str,
) -> Result<(), IoError> {
    let schema = get_schema(table_name)?;
    if check_if_table_exists(connection, table_name)? {
        return Ok(());
    }
    let mut columns = Vec::with_capacity(schema.len());
    for (column_name, column_type) in schema {
        let column_type = column_type.as_str().ok_or_else(|| {
            IoError::Schema(SchemaError::Invalid(format!(
                "{table_name}.{column_name} has no type"
            )))
        })?;
        columns.push(format!("{} {column_type}", quote_identifier(&column_name)));
    }
    connection.execute_batch(&format!(
        "CREATE TABLE {} ({})",
        quote_identifier(table_name),
        columns.join(", ")
    ))?;
    Ok(())
}

pub fn read_csv_folder(connection: &Connection, folder: impl AsRef<Path>) -> Result<(), IoError> {
    read_csv_folder_impl(connection, folder.as_ref(), true)
}

pub fn read_csv_folder_inferred(
    connection: &Connection,
    folder: impl AsRef<Path>,
) -> Result<(), IoError> {
    read_csv_folder_impl(connection, folder.as_ref(), false)
}

fn read_csv_folder_impl(
    connection: &Connection,
    folder: &Path,
    use_schema: bool,
) -> Result<(), IoError> {
    let schemas = schema_per_table_name(&schema()?)?;
    let mut paths = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    for path in paths {
        if path.extension().and_then(|extension| extension.to_str()) != Some("csv") {
            continue;
        }
        let filename = path
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or_else(|| IoError::NonUnicodePath(path.clone()))?;
        let table_name = filename.replace('-', "_");
        let path_str = path
            .to_str()
            .ok_or_else(|| IoError::NonUnicodePath(path.clone()))?;
        let mut options = String::new();
        if let Some(columns) = schemas.get(&table_name).filter(|_| use_schema) {
            let columns = columns.as_object().ok_or_else(|| {
                IoError::Schema(SchemaError::Invalid(format!("{table_name} is not a table")))
            })?;
            if !columns.is_empty() {
                let mut types = Vec::with_capacity(columns.len());
                for (column_name, column_type) in columns {
                    let column_type = column_type.as_str().ok_or_else(|| {
                        IoError::Schema(SchemaError::Invalid(format!(
                            "{table_name}.{column_name} has no type"
                        )))
                    })?;
                    types.push(format!(
                        "'{}': '{}'",
                        column_name.replace('\'', "''"),
                        column_type.replace('\'', "''")
                    ));
                }
                options = format!(", types = {{{}}}", types.join(", "));
            }
        }
        connection.execute(
            &format!(
                "CREATE OR REPLACE TABLE {} AS SELECT * FROM read_csv_auto(?, header = true{options})",
                quote_identifier(&table_name)
            ),
            params![path_str],
        )?;
    }
    Ok(())
}

/// Export the same nonempty var_*, cons_* and obj_* tables as upstream.
/// Call save_solution before exporting.
pub fn export_solution_to_csv_files(
    connection: &Connection,
    folder: impl AsRef<Path>,
) -> Result<(), IoError> {
    let folder = folder.as_ref();
    fs::create_dir_all(folder)?;
    let mut statement = connection.prepare(
        "SELECT table_name FROM duckdb_tables() WHERE estimated_size > 0
         AND (starts_with(table_name, 'var_') OR starts_with(table_name, 'cons_')
              OR starts_with(table_name, 'obj_')) ORDER BY table_name",
    )?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<duckdb::Result<Vec<_>>>()?;
    for name in names {
        let path = folder.join(format!("{name}.csv"));
        let path_str = path
            .to_str()
            .ok_or_else(|| IoError::NonUnicodePath(path.clone()))?;
        connection.execute_batch(&format!(
            "COPY {} TO '{}' (HEADER, DELIMITER ',')",
            quote_identifier(&name),
            path_str.replace('\'', "''"),
        ))?;
    }
    Ok(())
}
