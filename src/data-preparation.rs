use std::fmt;

use duckdb::{params, Connection};
use serde_json::Value;

use crate::input_schemas::{schema, Schema, SchemaError};
use crate::utils::{check_if_table_exists, quote_identifier};

const TABLES_ALLOWED_TO_BE_MISSING: &[&str] = &[
    "assets_profiles",
    "assets_rep_periods_partitions",
    "assets_timeframe_partitions",
    "assets_timeframe_profiles",
    "flows_profiles",
    "flows_relationships",
    "flows_rep_periods_partitions",
    "investment_group_asset",
    "investment_group_asset_membership",
    "profiles_rep_periods",
    "profiles_timeframe",
    "stochastic_scenario",
];

#[derive(Debug)]
pub enum DefaultsError {
    Schema(SchemaError),
    Database(duckdb::Error),
    Cleanup {
        original: duckdb::Error,
        cleanup: duckdb::Error,
    },
    MissingRequiredColumn {
        table: String,
        column: String,
    },
}

impl fmt::Display for DefaultsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Schema(error) => write!(f, "{error}"),
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Cleanup { original, cleanup } => {
                write!(f, "database error: {original}; cleanup failed: {cleanup}")
            }
            Self::MissingRequiredColumn { table, column } => {
                write!(
                    f,
                    "Column '{column}' of table '{table}' does not have a default"
                )
            }
        }
    }
}

impl std::error::Error for DefaultsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Schema(error) => Some(error),
            Self::Database(error) => Some(error),
            Self::Cleanup { original, .. } => Some(original),
            Self::MissingRequiredColumn { .. } => None,
        }
    }
}

impl From<SchemaError> for DefaultsError {
    fn from(error: SchemaError) -> Self {
        Self::Schema(error)
    }
}

impl From<duckdb::Error> for DefaultsError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

fn schema_default(value: &Value) -> Result<String, DefaultsError> {
    match value {
        Value::Null => Ok("NULL".to_owned()),
        Value::String(value) => Ok(format!("'{}'", value.replace('\'', "''"))),
        Value::Bool(_) | Value::Number(_) => Ok(value.to_string()),
        _ => Err(SchemaError::Invalid("default must be a scalar".to_owned()).into()),
    }
}

fn sql_arguments_for_defaults(
    connection: &Connection,
    table: &str,
    table_schema: &Schema,
) -> Result<(String, String), DefaultsError> {
    let mut statement = connection.prepare(
        "SELECT column_name, data_type, column_default FROM duckdb_columns() \
         WHERE table_name = ? ORDER BY column_index",
    )?;
    let columns = statement
        .query_map(params![table], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    let mut creation = Vec::new();
    let mut selection = Vec::new();

    for (name, existing_type, existing_default) in &columns {
        let metadata = table_schema.get(name);
        let column_type = match metadata {
            Some(metadata) => metadata
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| SchemaError::Invalid(format!("{table}.{name} has no type")))?,
            None => existing_type,
        };
        let default = match metadata.and_then(|m| m.get("default")) {
            Some(value) if !value.is_null() => Some(schema_default(value)?),
            _ => existing_default
                .clone()
                .filter(|value| value != "NULL" && !value.is_empty()),
        };
        let name = quote_identifier(name);
        let cast = format!("{name}::{column_type}");
        match default {
            Some(default) => {
                creation.push(format!("{name} {column_type} DEFAULT {default}"));
                selection.push(format!("COALESCE({cast}, {default}) AS {name}"));
            }
            None => {
                creation.push(format!("{name} {column_type}"));
                selection.push(format!("{cast} AS {name}"));
            }
        }
    }
    for (name, metadata) in table_schema {
        if columns.iter().any(|(existing, _, _)| existing == name) {
            continue;
        }
        let column_type = metadata
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| SchemaError::Invalid(format!("{table}.{name} has no type")))?;
        let default =
            metadata
                .get("default")
                .ok_or_else(|| DefaultsError::MissingRequiredColumn {
                    table: table.to_owned(),
                    column: name.clone(),
                })?;
        let default = schema_default(default)?;
        let name = quote_identifier(name);
        if default == "NULL" {
            creation.push(format!("{name} {column_type}"));
        } else {
            creation.push(format!("{name} {column_type} DEFAULT {default}"));
        }
        selection.push(format!("{default}::{column_type} AS {name}"));
    }
    Ok((creation.join(", "), selection.join(", ")))
}

fn rebuild_table_with_defaults(
    connection: &Connection,
    table: &str,
    table_schema: &Schema,
) -> Result<(), DefaultsError> {
    let (creation, selection) = sql_arguments_for_defaults(connection, table, table_schema)?;
    let temp = quote_identifier(&format!("t_new_{table}"));
    let name = quote_identifier(table);
    connection.execute_batch(&format!("CREATE TABLE {temp} ({creation})"))?;
    if let Err(original) = connection.execute_batch(&format!(
        "INSERT INTO {temp} BY NAME SELECT {selection} FROM {name}"
    )) {
        return match connection.execute_batch(&format!("DROP TABLE {temp}")) {
            Ok(()) => Err(original.into()),
            Err(cleanup) => Err(DefaultsError::Cleanup { original, cleanup }),
        };
    }
    let is_table: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM duckdb_tables() WHERE table_name = ?)",
        params![table],
        |row| row.get(0),
    )?;
    let kind = if is_table { "TABLE" } else { "VIEW" };
    connection.execute_batch(&format!(
        "DROP {kind} {name}; ALTER TABLE {temp} RENAME TO {name}"
    ))?;
    Ok(())
}

pub fn populate_with_defaults(connection: &Connection) -> Result<(), DefaultsError> {
    let schema = schema()?;
    for (table, columns) in &schema {
        if table == "model_parameters" {
            continue;
        }
        if TABLES_ALLOWED_TO_BE_MISSING.contains(&table.as_str())
            && !check_if_table_exists(connection, table)?
        {
            continue;
        }
        let columns = columns
            .as_object()
            .ok_or_else(|| SchemaError::Invalid(format!("{table} is not a table")))?;
        rebuild_table_with_defaults(connection, table, columns)?;
    }
    let mut model_schema = schema
        .get("model_parameters")
        .and_then(Value::as_object)
        .ok_or_else(|| SchemaError::Invalid("model_parameters is not a table".to_owned()))?
        .clone();
    model_schema.shift_remove("discount_year");
    if check_if_table_exists(connection, "model_parameters")? {
        rebuild_table_with_defaults(connection, "model_parameters", &model_schema)?;
    } else {
        let (creation, _) =
            sql_arguments_for_defaults(connection, "model_parameters", &model_schema)?;
        connection.execute_batch(&format!("CREATE TABLE model_parameters ({creation})"))?;
    }
    connection.execute_batch(
        "ALTER TABLE model_parameters ADD COLUMN IF NOT EXISTS discount_year INTEGER",
    )?;
    let count: i64 = connection.query_row("SELECT COUNT(*) FROM model_parameters", [], |row| {
        row.get(0)
    })?;
    if count == 0 {
        connection.execute_batch("INSERT INTO model_parameters DEFAULT VALUES")?;
    }
    connection.execute_batch(
        "UPDATE model_parameters SET discount_year =
         (SELECT MIN(milestone_year) FROM rep_periods_data)
         WHERE discount_year IS NULL",
    )?;
    Ok(())
}

pub fn create_merged_tables(connection: &Connection) -> duckdb::Result<()> {
    connection.execute_batch(include_str!("sql/create-merged-tables.sql"))
}

#[derive(Debug)]
pub enum PartitionError {
    Database(duckdb::Error),
    Duration(DurationError),
    BlockOverflow,
}

impl fmt::Display for PartitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Duration(error) => write!(f, "{error}"),
            Self::BlockOverflow => write!(f, "partition time block overflow"),
        }
    }
}

impl std::error::Error for PartitionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Duration(error) => Some(error),
            Self::BlockOverflow => None,
        }
    }
}

impl From<duckdb::Error> for PartitionError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<DurationError> for PartitionError {
    fn from(error: DurationError) -> Self {
        Self::Duration(error)
    }
}

fn time_blocks(
    specification: &str,
    partition: &str,
    length: i64,
) -> Result<Vec<(i64, i64)>, PartitionError> {
    let mut start = 1_i64;
    compute_durations(specification, partition, Some(length))?
        .into_iter()
        .map(|duration| {
            let next = start
                .checked_add(duration)
                .ok_or(PartitionError::BlockOverflow)?;
            let end = next.checked_sub(1).ok_or(PartitionError::BlockOverflow)?;
            let block = (start, end);
            start = next;
            Ok(block)
        })
        .collect()
}

pub fn create_unrolled_partition_tables(connection: &Connection) -> Result<(), PartitionError> {
    connection.execute_batch(
        "CREATE OR REPLACE TEMP TABLE t_explicit_assets_rep_periods_partitions AS
         SELECT asset.asset, rep_periods_data.milestone_year, rep_periods_data.rep_period,
                COALESCE(arpp.specification, 'uniform') AS specification,
                COALESCE(arpp.partition::string, '1') AS partition, rep_periods_data.num_timesteps
         FROM asset CROSS JOIN rep_periods_data
         LEFT JOIN assets_rep_periods_partitions AS arpp
           ON asset.asset = arpp.asset
          AND rep_periods_data.milestone_year = arpp.milestone_year
          AND rep_periods_data.rep_period = arpp.rep_period
         ORDER BY rep_periods_data.milestone_year, rep_periods_data.rep_period;
         CREATE OR REPLACE TEMP TABLE t_explicit_flows_rep_periods_partitions AS
         SELECT flow.from_asset, flow.to_asset, rep_periods_data.milestone_year,
                rep_periods_data.rep_period, COALESCE(frpp.specification, 'uniform') AS specification,
                COALESCE(frpp.partition::string, '1') AS partition,
                flow_commission.capacity_coefficient, flow_commission.conversion_coefficient,
                flow_commission.storage_coefficient, rep_periods_data.num_timesteps
         FROM flow CROSS JOIN rep_periods_data
         LEFT JOIN flow_commission ON flow.from_asset = flow_commission.from_asset
          AND flow.to_asset = flow_commission.to_asset
          AND rep_periods_data.milestone_year = flow_commission.commission_year
         LEFT JOIN flows_rep_periods_partitions AS frpp
           ON flow.from_asset = frpp.from_asset AND flow.to_asset = frpp.to_asset
          AND rep_periods_data.milestone_year = frpp.milestone_year
          AND rep_periods_data.rep_period = frpp.rep_period
         LEFT JOIN (
             SELECT from_asset, to_asset, milestone_year FROM flow_both
             GROUP BY from_asset, to_asset, milestone_year
         ) AS t ON flow.from_asset = t.from_asset AND flow.to_asset = t.to_asset
          AND rep_periods_data.milestone_year = t.milestone_year
         ORDER BY rep_periods_data.milestone_year, rep_periods_data.rep_period;
         CREATE OR REPLACE TABLE asset_time_resolution_rep_period
          (asset STRING, milestone_year INT, rep_period INT, time_block_start INT, time_block_end INT);
         CREATE OR REPLACE TABLE flow_time_resolution_rep_period
          (from_asset STRING, to_asset STRING, milestone_year INT, rep_period INT,
           capacity_coefficient DOUBLE, conversion_coefficient DOUBLE, storage_coefficient DOUBLE,
           time_block_start INT, time_block_end INT);
         CREATE OR REPLACE TEMP TABLE t_explicit_assets_timeframe_partitions AS
         WITH t_relevant_assets AS (
             SELECT DISTINCT asset.asset, timeframe_data.milestone_year
             FROM asset CROSS JOIN timeframe_data WHERE asset.use_inter_period_constraints
         )
         SELECT t_relevant_assets.asset, t_relevant_assets.milestone_year,
                COALESCE(atp.specification, 'uniform') AS specification,
                COALESCE(atp.partition, '1') AS partition
         FROM t_relevant_assets LEFT JOIN assets_timeframe_partitions AS atp
          ON t_relevant_assets.asset = atp.asset AND t_relevant_assets.milestone_year = atp.milestone_year;
         CREATE OR REPLACE TABLE asset_time_resolution_inter_period
          (asset STRING, milestone_year INT, scenario INT, period_block_start INT, period_block_end INT);",
    )?;
    {
        let mut statement = connection.prepare(
            "SELECT asset, milestone_year, rep_period, specification, partition, num_timesteps
             FROM t_explicit_assets_rep_periods_partitions",
        )?;
        let mut rows = statement.query([])?;
        let mut appender = connection.appender("asset_time_resolution_rep_period")?;
        while let Some(row) = rows.next()? {
            let asset: String = row.get(0)?;
            let year: i32 = row.get(1)?;
            let period: i32 = row.get(2)?;
            let specification: String = row.get(3)?;
            let partition: String = row.get(4)?;
            let length: i64 = row.get(5)?;
            for (start, end) in time_blocks(&specification, &partition, length)? {
                appender.append_row(params![asset, year, period, start, end])?;
            }
        }
        appender.flush()?;
    }
    {
        let mut statement = connection.prepare(
            "SELECT from_asset, to_asset, milestone_year, rep_period, specification, partition,
                    capacity_coefficient, conversion_coefficient, storage_coefficient, num_timesteps
             FROM t_explicit_flows_rep_periods_partitions",
        )?;
        let mut rows = statement.query([])?;
        let mut appender = connection.appender("flow_time_resolution_rep_period")?;
        while let Some(row) = rows.next()? {
            let from: String = row.get(0)?;
            let to: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let period: i32 = row.get(3)?;
            let specification: String = row.get(4)?;
            let partition: String = row.get(5)?;
            let capacity: Option<f64> = row.get(6)?;
            let conversion: Option<f64> = row.get(7)?;
            let storage: Option<f64> = row.get(8)?;
            let length: i64 = row.get(9)?;
            for (start, end) in time_blocks(&specification, &partition, length)? {
                appender.append_row(params![
                    from, to, year, period, capacity, conversion, storage, start, end
                ])?;
            }
        }
        appender.flush()?;
    }
    {
        let mut statement = connection.prepare(
            "SELECT asset, sub.milestone_year, sub.scenario, specification, partition, num_periods
             FROM t_explicit_assets_timeframe_partitions AS main
             LEFT JOIN (
                 SELECT milestone_year, scenario, MAX(period::BIGINT) AS num_periods
                 FROM rep_periods_mapping GROUP BY milestone_year, scenario
             ) AS sub ON main.milestone_year = sub.milestone_year",
        )?;
        let mut rows = statement.query([])?;
        let mut appender = connection.appender("asset_time_resolution_inter_period")?;
        while let Some(row) = rows.next()? {
            let asset: String = row.get(0)?;
            let year: i32 = row.get(1)?;
            let scenario: i32 = row.get(2)?;
            let specification: String = row.get(3)?;
            let partition: String = row.get(4)?;
            let length: i64 = row.get(5)?;
            for (start, end) in time_blocks(&specification, &partition, length)? {
                appender.append_row(params![asset, year, scenario, start, end])?;
            }
        }
        appender.flush()?;
    }
    Ok(())
}

pub fn create_lowest_resolution_table(connection: &Connection) -> Result<(), PartitionError> {
    for merged in [
        "merged_all_flows",
        "merged_flows_relationship",
        "merged_flows_conversion_balance",
        "merged_storage_balance",
    ] {
        let target = merged.replacen("merged", "t_lowest", 1);
        connection.execute_batch(&format!(
            "CREATE OR REPLACE TEMP TABLE {target}
             (asset STRING, milestone_year INT, rep_period INT,
              time_block_start INT, time_block_end INT)"
        ))?;
        let mut statement = connection.prepare(&format!(
            "SELECT asset, milestone_year, rep_period, time_block_start, time_block_end
             FROM {merged} ORDER BY asset, milestone_year, rep_period, time_block_start"
        ))?;
        let mut rows = statement.query([])?;
        let mut appender = connection.appender(&target)?;
        let mut group: Option<(String, i32, i32)> = None;
        let mut start = 0_i32;
        let mut end = 0_i32;
        while let Some(row) = rows.next()? {
            let next_group = (
                row.get::<_, String>(0)?,
                row.get::<_, i32>(1)?,
                row.get::<_, i32>(2)?,
            );
            let row_start: i32 = row.get(3)?;
            let row_end: i32 = row.get(4)?;
            if group.as_ref() != Some(&next_group) {
                if let Some((asset, year, period)) = &group {
                    if start != 0 && start <= end {
                        appender.append_row(params![asset, year, period, start, end])?;
                    }
                }
                group = Some(next_group);
                start = 1;
                end = row_end;
            }
            if row_start > start {
                let (asset, year, period) = group.as_ref().expect("group initialized above");
                appender.append_row(params![asset, year, period, start, end])?;
                start = end.checked_add(1).ok_or(PartitionError::BlockOverflow)?;
                end = row_end;
            } else {
                end = end.max(row_end);
            }
        }
        if let Some((asset, year, period)) = &group {
            if start > 0 && start <= end {
                appender.append_row(params![asset, year, period, start, end])?;
            }
        }
        appender.flush()?;
    }
    Ok(())
}

pub fn create_highest_resolution_table(connection: &Connection) -> duckdb::Result<()> {
    for merged in [
        "merged_in_flows",
        "merged_out_flows",
        "merged_assets_and_out_flows",
        "merged_all_flows",
        "merged_flows_and_connecting_assets",
    ] {
        let target = merged.replacen("merged", "t_highest", 1);
        connection.execute_batch(&format!(
            "CREATE OR REPLACE TEMP TABLE {target} AS
             SELECT merged.asset, merged.milestone_year, merged.rep_period, merged.time_block_start,
                    lead(merged.time_block_start - 1, 1, rep_periods_data.num_timesteps)
                      OVER (PARTITION BY merged.asset, merged.milestone_year, merged.rep_period
                            ORDER BY merged.time_block_start) AS time_block_end
             FROM (SELECT DISTINCT asset, milestone_year, rep_period, time_block_start
                   FROM {merged}) AS merged
             LEFT JOIN rep_periods_data
               ON merged.milestone_year = rep_periods_data.milestone_year
              AND merged.rep_period = rep_periods_data.rep_period
             ORDER BY merged.asset, merged.milestone_year, merged.rep_period, time_block_start"
        ))?;
    }
    Ok(())
}

/// Mirrors upstream `create_internal_tables!`: create missing optional tables,
/// scenario probabilities, (optionally) validate, then build the partition,
/// merged and resolution tables. Unlike model compilation, it does not
/// populate defaults.
pub fn create_internal_tables(
    connection: &Connection,
    skip_validation: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    for &table in TABLES_ALLOWED_TO_BE_MISSING {
        crate::io::create_empty_unless_exists(connection, table)?;
    }
    calculate_stochastic_scenario_probabilities(connection)?;
    if !skip_validation {
        crate::data_validation::validate_data(connection)?;
    }
    create_unrolled_partition_tables(connection)?;
    create_merged_tables(connection)?;
    create_lowest_resolution_table(connection)?;
    create_highest_resolution_table(connection)?;
    Ok(())
}

pub fn calculate_stochastic_scenario_probabilities(connection: &Connection) -> duckdb::Result<()> {
    let count: i64 =
        connection.query_row("SELECT COUNT(*) FROM stochastic_scenario", [], |row| {
            row.get(0)
        })?;
    if count > 0 {
        return Ok(());
    }

    let mut statement = connection.prepare("SELECT DISTINCT scenario FROM rep_periods_mapping")?;
    let scenarios = statement
        .query_map([], |row| row.get::<_, i32>(0))?
        .collect::<duckdb::Result<Vec<_>>>()?;
    let values = scenarios
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TABLE stochastic_scenario AS \
         SELECT unnest([{values}]) AS scenario, 1.0 / {} AS probability, '' AS description",
        scenarios.len()
    ))
}

#[derive(Debug)]
pub enum DurationError {
    InvalidSpecification(String),
    MissingUniformLength,
    InvalidNumber(std::num::ParseIntError),
    InvalidRepetition,
    InvalidMathAtom(String),
}

impl fmt::Display for DurationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSpecification(value) => {
                write!(f, "row specification '{value}' is not valid")
            }
            Self::MissingUniformLength => write!(f, "uniform partition requires a horizon length"),
            Self::InvalidNumber(error) => write!(f, "invalid partition integer: {error}"),
            Self::InvalidRepetition => write!(f, "invalid partition repetition count"),
            Self::InvalidMathAtom(atom) => write!(f, "invalid partition expression '{atom}'"),
        }
    }
}

impl std::error::Error for DurationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidNumber(error) => Some(error),
            _ => None,
        }
    }
}

fn parse_integer(value: &str) -> Result<i64, DurationError> {
    value.trim().parse().map_err(DurationError::InvalidNumber)
}

pub fn compute_durations(
    specification: &str,
    partition: &str,
    max_length_uniform: Option<i64>,
) -> Result<Vec<i64>, DurationError> {
    match specification {
        "uniform" => {
            let length = max_length_uniform.ok_or(DurationError::MissingUniformLength)?;
            let step = parse_integer(partition)?;
            let count = length
                .checked_div(step)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(DurationError::InvalidRepetition)?;
            Ok(vec![step; count])
        }
        "explicit" => partition.split(';').map(parse_integer).collect(),
        "math" => {
            let mut durations = Vec::new();
            for atom in partition.split('+') {
                let (count, duration) = atom
                    .split_once('x')
                    .ok_or_else(|| DurationError::InvalidMathAtom(atom.to_owned()))?;
                let count = usize::try_from(parse_integer(count)?)
                    .map_err(|_| DurationError::InvalidRepetition)?;
                let duration = parse_integer(duration)?;
                durations.extend(std::iter::repeat(duration).take(count));
            }
            Ok(durations)
        }
        _ => Err(DurationError::InvalidSpecification(
            specification.to_owned(),
        )),
    }
}
