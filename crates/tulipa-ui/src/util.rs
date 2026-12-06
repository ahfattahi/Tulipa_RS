use std::fmt;

use duckdb::types::{TimeUnit, ValueRef};
use duckdb::{Connection, ToSql};
use serde_json::{Map, Number, Value};

/// Error returned by API handlers; rendered as `{"error": message}`.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: 404,
            message: message.into(),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

macro_rules! bad_request_from {
    ($($type:ty),*) => {$(
        impl From<$type> for ApiError {
            fn from(error: $type) -> Self {
                Self::bad_request(error.to_string())
            }
        }
    )*};
}

bad_request_from!(
    duckdb::Error,
    std::io::Error,
    serde_json::Error,
    String,
    &str,
    Box<dyn std::error::Error>,
    Box<dyn std::error::Error + Send + Sync>
);

pub type ApiResult<T = Value> = Result<T, ApiError>;

/// Quote a string as a SQL literal.
pub fn sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Quote an identifier for DuckDB.
pub fn sql_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn days_to_date(days: i64) -> String {
    // Civil-from-days (Howard Hinnant), valid for the proleptic Gregorian calendar.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn float(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// Convert one DuckDB cell to JSON. Non-finite floats become `null`.
pub fn value_to_json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Boolean(v) => Value::Bool(v),
        ValueRef::TinyInt(v) => v.into(),
        ValueRef::SmallInt(v) => v.into(),
        ValueRef::Int(v) => v.into(),
        ValueRef::BigInt(v) => v.into(),
        ValueRef::HugeInt(v) => i64::try_from(v).map_or_else(|_| float(v as f64), Value::from),
        ValueRef::UTinyInt(v) => v.into(),
        ValueRef::USmallInt(v) => v.into(),
        ValueRef::UInt(v) => v.into(),
        ValueRef::UBigInt(v) => v.into(),
        ValueRef::Float(v) => float(f64::from(v)),
        ValueRef::Double(v) => float(v),
        ValueRef::Decimal(v) => v.to_string().parse::<f64>().map_or(Value::Null, float),
        ValueRef::Text(bytes) => Value::String(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Date32(days) => Value::String(days_to_date(i64::from(days))),
        ValueRef::Timestamp(unit, v) => {
            let seconds = match unit {
                TimeUnit::Second => v as f64,
                TimeUnit::Millisecond => v as f64 / 1e3,
                TimeUnit::Microsecond => v as f64 / 1e6,
                TimeUnit::Nanosecond => v as f64 / 1e9,
            };
            float(seconds)
        }
        ValueRef::Enum(..) => Value::Null,
        other => match other.to_owned() {
            duckdb::types::Value::Text(text) => Value::String(text),
            _ => Value::Null,
        },
    }
}

/// Run a query and return each row as a JSON object keyed by column name.
pub fn query_rows(connection: &Connection, sql: &str, params: &[&dyn ToSql]) -> ApiResult<Vec<Value>> {
    // Enums and other exotic types are cast to text by wrapping the query.
    let mut statement = connection.prepare(sql)?;
    let mut rows = statement.query(params)?;
    let names: Vec<String> = rows
        .as_ref()
        .map(|statement| statement.column_names())
        .unwrap_or_default();
    let mut output = Vec::new();
    while let Some(row) = rows.next()? {
        let mut object = Map::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            object.insert(name.clone(), value_to_json(row.get_ref(index)?));
        }
        output.push(Value::Object(object));
    }
    Ok(output)
}

/// First row of a query, or an empty object.
pub fn first_row(connection: &Connection, sql: &str) -> ApiResult<Value> {
    Ok(query_rows(connection, sql, &[])?
        .into_iter()
        .next()
        .unwrap_or_else(|| Value::Object(Map::new())))
}

/// Whether a table or view exists in the connection's default schema.
pub fn table_exists(connection: &Connection, name: &str) -> bool {
    connection
        .query_row(
            "SELECT count(*) FROM information_schema.tables WHERE table_name = ?",
            [name],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count > 0)
        .unwrap_or(false)
}

/// Column names of a table, or empty when it does not exist.
pub fn table_columns(connection: &Connection, name: &str) -> Vec<String> {
    let Ok(mut statement) = connection.prepare(
        "SELECT column_name FROM information_schema.columns WHERE table_name = ? ORDER BY ordinal_position",
    ) else {
        return Vec::new();
    };
    statement
        .query_map([name], |row| row.get::<_, String>(0))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

pub fn now_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_rows_to_json_objects() {
        let connection = Connection::open_in_memory().unwrap();
        let rows = query_rows(
            &connection,
            "SELECT 1::INTEGER AS a, 'x' AS b, NULL AS c, 2.5::DOUBLE AS d, DATE '2024-02-29' AS e, 'nan'::DOUBLE AS f",
            &[],
        )
        .unwrap();
        assert_eq!(
            rows[0],
            serde_json::json!({"a": 1, "b": "x", "c": null, "d": 2.5, "e": "2024-02-29", "f": null})
        );
    }
}
