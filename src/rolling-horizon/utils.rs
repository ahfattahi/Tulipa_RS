use crate::utils::quote_identifier;
use duckdb::{params, Connection};
use std::error::Error;
use std::io;

pub fn copy_table(
    source: &Connection,
    target: &Connection,
    source_name: &str,
    target_name: &str,
) -> Result<(), Box<dyn Error>> {
    let mut columns = source.prepare(
        "SELECT column_name,data_type FROM duckdb_columns() WHERE table_name=? ORDER BY column_index",
    )?;
    let types = columns
        .query_map(params![source_name], |row| {
            Ok(format!(
                "{} {}",
                quote_identifier(&row.get::<_, String>(0)?),
                row.get::<_, String>(1)?,
            ))
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    if types.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("missing table {source_name}"),
        )
        .into());
    }
    target.execute_batch(&format!(
        "CREATE OR REPLACE TABLE {} ({})",
        quote_identifier(target_name),
        types.join(", ")
    ))?;
    let mut statement =
        source.prepare(&format!("SELECT * FROM {}", quote_identifier(source_name)))?;
    let mut appender = target.appender(target_name)?;
    for batch in statement.query_arrow([])? {
        appender.append_record_batch(batch)?;
    }
    appender.flush()?;
    Ok(())
}

pub fn validate_rolling_horizon_input(
    connection: &Connection,
    move_forward: i32,
    length: i32,
) -> Result<(), Box<dyn Error>> {
    if move_forward <= 0 || length < move_forward {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "rolling horizon requires 0 < move_forward <= opt_window_length",
        )
        .into());
    }
    let mut statement = connection.prepare(
        "SELECT a.asset,m.milestone_year FROM asset a LEFT JOIN asset_milestone m USING(asset)
         WHERE a.type='storage' AND m.initial_storage_level IS NULL ORDER BY a.asset,m.milestone_year",
    )?;
    let missing = statement
        .query_map([], |row| {
            Ok(format!(
                "{} ({})",
                row.get::<_, String>(0)?,
                row.get::<_, i32>(1)?,
            ))
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    if !missing.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Rolling horizon requires initial_storage_level for storage assets: {}",
                missing.join(", ")
            ),
        )
        .into());
    }
    let bad_periods: i64 = connection.query_row(
        "SELECT count(*) FROM (SELECT max(rep_period) AS n FROM rep_periods_data GROUP BY milestone_year) WHERE n!=1",
        [], |row| row.get(0),
    )?;
    if bad_periods != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "rolling horizon requires representative period 1 only",
        )
        .into());
    }
    let mut statement = connection.prepare(
        "SELECT table_name FROM duckdb_tables() WHERE ends_with(table_name,'_partitions') ORDER BY table_name",
    )?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<duckdb::Result<Vec<_>>>()?;
    for name in names {
        let mut statement = connection.prepare(&format!(
            "SELECT specification, partition FROM {}",
            quote_identifier(&name)
        ))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let specification: String = row.get(0)?;
            let partition: String = row.get(1)?;
            let partition = partition.parse::<i32>().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid rolling horizon partition in {name}"),
                )
            })?;
            if specification != "uniform"
                || partition <= 0
                || move_forward % partition != 0
                || length % partition != 0
            {
                return Err(io::Error::new(io::ErrorKind::InvalidInput,
                    format!("rolling horizon requires uniform partitions dividing both window sizes in {name}")).into());
            }
        }
    }
    Ok(())
}

pub fn save_window_table(
    full: &Connection,
    window: &Connection,
    table: &str,
    columns: &[String],
    start: i32,
    move_forward: i32,
    horizon: i32,
    debug_window: Option<i32>,
) -> Result<(), Box<dyn Error>> {
    let staging = format!("t_rolling_{table}");
    copy_table(window, full, table, &staging)?;
    let mut statement = full.prepare(
        "SELECT column_name FROM duckdb_columns() WHERE table_name=? AND column_name IN
         ('asset','from_asset','to_asset','milestone_year','commission_year','rep_period') ORDER BY column_index",
    )?;
    let keys = statement
        .query_map(params![table], |row| row.get::<_, String>(0))?
        .collect::<duckdb::Result<Vec<_>>>()?;
    let table_name = quote_identifier(table);
    let staging_name = quote_identifier(&staging);
    let key_match = keys
        .iter()
        .map(|key| format!("f.{0}=w.{0}", quote_identifier(key)))
        .collect::<Vec<_>>()
        .join(" AND ");
    let remaining = move_forward.min(horizon - start + 1);
    for column in columns {
        let column = quote_identifier(column);
        full.execute_batch(&format!(
            "ALTER TABLE {table_name} ADD COLUMN IF NOT EXISTS {column} DOUBLE;
             UPDATE {table_name} f SET {column}=w.{column} FROM {staging_name} w
             WHERE {key_match} AND f.time_block_start={start}-1+w.time_block_start
                 AND w.time_block_end<={remaining}",
        ))?;
    }
    if let Some(id) = debug_window {
        let debug = quote_identifier(&format!("rolling_solution_{table}"));
        full.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {debug} (window_id INTEGER,var_id BIGINT,solution DOUBLE);
             INSERT INTO {debug} SELECT {id},f.id,w.solution FROM {staging_name} w
             LEFT JOIN {table_name} f ON {key_match}
                 AND f.time_block_start=({start}+w.time_block_start-2)%{horizon}+1",
        ))?;
    }
    full.execute_batch(&format!("DROP TABLE {staging_name}"))?;
    Ok(())
}
