use std::fmt;

use serde_json::{Map, Value};

pub type Schema = Map<String, Value>;

#[derive(Debug)]
pub enum SchemaError {
    Parse(serde_json::Error),
    Invalid(String),
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(f, "could not parse input schema: {error}"),
            Self::Invalid(message) => write!(f, "invalid input schema: {message}"),
        }
    }
}

impl std::error::Error for SchemaError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

pub fn schema() -> Result<Schema, SchemaError> {
    serde_json::from_str(include_str!("input-schemas.json")).map_err(SchemaError::Parse)
}

pub fn schema_per_table_name(schema: &Schema) -> Result<Schema, SchemaError> {
    let mut tables = Schema::new();
    for (table_name, columns) in schema {
        let columns = columns
            .as_object()
            .ok_or_else(|| SchemaError::Invalid(format!("{table_name} is not a table")))?;
        let mut types = Schema::new();
        for (column_name, metadata) in columns {
            let column_type = metadata
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    SchemaError::Invalid(format!("{table_name}.{column_name} has no type"))
                })?;
            types.insert(column_name.clone(), Value::String(column_type.to_owned()));
        }
        tables.insert(table_name.clone(), Value::Object(types));
    }
    Ok(tables)
}
