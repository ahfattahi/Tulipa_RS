//! Port of `src/io.jl` of TulipaClustering.jl 0.5.3: reading the profiles table from
//! DuckDB and writing clustering results.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use duckdb::types::Value;
use duckdb::Connection;

use crate::error::{Error, Result};
use crate::matrix::WeightMatrix;
use crate::profiles_table_layout::ProfilesTableLayout;
use crate::structures::{AuxiliaryClusteringData, ClusteringResult};
use crate::table::{Cell, DataTable};

/// SQL types of the columns of a table read from DuckDB (column name -> type).
pub type ColumnTypes = HashMap<String, String>;

/// Per-group metadata computed by [`crate::cluster`] (Julia `metadata_per_group`).
#[derive(Debug, Clone, PartialEq)]
pub struct GroupMetadata {
    /// Values of the `cols_to_groupby` columns of this group.
    pub group_values: Vec<Cell>,
    /// Number of periods per cross-by combination.
    pub num_periods: usize,
    /// Values of the `cols_to_crossby` columns, one entry per cross-by group.
    pub cross_values_list: Vec<Vec<(String, Cell)>>,
}

/// Clustering result of one group of `cols_to_groupby`.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupClusteringResult {
    /// `(column, value)` pairs of the group key.
    pub key: Vec<(String, Cell)>,
    pub metadata: GroupMetadata,
    pub result: ClusteringResult,
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn sql_category(sql_type: &str) -> &'static str {
    let t = sql_type.to_ascii_uppercase();
    match t.as_str() {
        "TINYINT" | "SMALLINT" | "INTEGER" | "BIGINT" | "HUGEINT" | "UTINYINT" | "USMALLINT"
        | "UINTEGER" | "UBIGINT" | "UHUGEINT" => "BIGINT",
        "FLOAT" | "DOUBLE" | "REAL" => "DOUBLE",
        "BOOLEAN" => "BOOLEAN",
        _ if t.starts_with("DECIMAL") => "DOUBLE",
        _ => "VARCHAR",
    }
}

fn value_to_cell(v: Value) -> Cell {
    match v {
        Value::Null => Cell::Null,
        Value::Boolean(b) => Cell::Bool(b),
        Value::TinyInt(i) => Cell::Int(i.into()),
        Value::SmallInt(i) => Cell::Int(i.into()),
        Value::Int(i) => Cell::Int(i.into()),
        Value::BigInt(i) => Cell::Int(i),
        Value::UTinyInt(i) => Cell::Int(i.into()),
        Value::USmallInt(i) => Cell::Int(i.into()),
        Value::UInt(i) => Cell::Int(i.into()),
        Value::Float(f) => Cell::Float(f.into()),
        Value::Double(f) => Cell::Float(f),
        Value::Text(s) => Cell::Text(s),
        other => Cell::Text(format!("{other:?}")),
    }
}

/// Reads a whole table (or view / qualified name) into a [`DataTable`].
///
/// Integer columns are read as `i64`, floating point and decimal columns as
/// `f64`, booleans as `bool` and everything else as text. The original SQL
/// types are returned as well so results can be written back with them.
pub fn read_table(connection: &Connection, table: &str) -> Result<(DataTable, ColumnTypes)> {
    let mut describe = connection.prepare(&format!("DESCRIBE SELECT * FROM {table}"))?;
    let columns: Vec<(String, String)> = describe
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let select: Vec<String> = columns
        .iter()
        .map(|(name, ty)| format!("CAST({} AS {})", quote_ident(name), sql_category(ty)))
        .collect();
    let mut table_out = DataTable::new();
    let mut values: Vec<Vec<Cell>> = vec![Vec::new(); columns.len()];
    if !columns.is_empty() {
        let mut stmt = connection.prepare(&format!("SELECT {} FROM {table}", select.join(", ")))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            for (i, col) in values.iter_mut().enumerate() {
                col.push(value_to_cell(row.get::<_, Value>(i)?));
            }
        }
    }
    let mut types = ColumnTypes::new();
    for ((name, ty), col) in columns.into_iter().zip(values) {
        table_out.push_column(name.clone(), col)?;
        types.insert(name, ty);
    }
    Ok((table_out, types))
}

fn infer_type(col: &[Cell]) -> &'static str {
    let mut has_int = false;
    let mut has_float = false;
    let mut has_bool = false;
    let mut has_text = false;
    for c in col {
        match c {
            Cell::Null => {}
            Cell::Int(_) => has_int = true,
            Cell::Float(_) => has_float = true,
            Cell::Bool(_) => has_bool = true,
            Cell::Text(_) => has_text = true,
        }
    }
    match (has_int, has_float, has_bool, has_text) {
        (_, _, _, true) => "VARCHAR",
        (true, false, false, false) => "BIGINT",
        (_, true, false, false) => "DOUBLE",
        (false, false, true, false) => "BOOLEAN",
        (false, false, false, false) => "VARCHAR",
        _ => "VARCHAR",
    }
}

fn cell_to_value(c: &Cell, staging_type: &str) -> Value {
    match (c, staging_type) {
        (Cell::Null, _) => Value::Null,
        (Cell::Int(i), "BIGINT") => Value::BigInt(*i),
        (Cell::Int(i), "DOUBLE") => Value::Double(*i as f64),
        (Cell::Float(f), "DOUBLE") => Value::Double(*f),
        (Cell::Bool(b), "BOOLEAN") => Value::Boolean(*b),
        (Cell::Text(s), _) => Value::Text(s.clone()),
        (other, _) => Value::Text(other.to_string()),
    }
}

static STAGING_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Writes `table` to `{prefix}{name}` (`CREATE OR REPLACE TABLE`). Column types
/// come from `types` when available and are inferred otherwise.
pub(crate) fn write_table(
    connection: &Connection,
    prefix: &str,
    name: &str,
    table: &DataTable,
    types: &ColumnTypes,
) -> Result<()> {
    if table.ncols() == 0 {
        return Err(Error::Argument(format!(
            "cannot write table '{name}' without columns"
        )));
    }
    let staging = format!(
        "__tulipa_clustering_staging_{}_{}",
        std::process::id(),
        STAGING_COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let staging_types: Vec<&str> = (0..table.ncols())
        .map(|i| infer_type(table.column_at(i)))
        .collect();
    let defs: Vec<String> = table
        .names()
        .iter()
        .zip(&staging_types)
        .map(|(n, t)| format!("{} {t}", quote_ident(n)))
        .collect();
    connection.execute_batch(&format!(
        "CREATE TABLE main.{} ({})",
        quote_ident(&staging),
        defs.join(", ")
    ))?;
    let result = (|| -> Result<()> {
        {
            let mut appender = connection.appender(&staging)?;
            for r in 0..table.nrows() {
                let row: Vec<Value> = (0..table.ncols())
                    .map(|c| cell_to_value(&table.column_at(c)[r], staging_types[c]))
                    .collect();
                appender.append_row(duckdb::appender_params_from_iter(row))?;
            }
            appender.flush()?;
        }
        let select: Vec<String> = table
            .names()
            .iter()
            .zip(&staging_types)
            .map(|(n, st)| {
                let ty = types.get(n).map(String::as_str).unwrap_or(st);
                format!("CAST({q} AS {ty}) AS {q}", q = quote_ident(n))
            })
            .collect();
        connection.execute_batch(&format!(
            "CREATE OR REPLACE TABLE {prefix}{} AS SELECT {} FROM main.{}",
            quote_ident(name),
            select.join(", "),
            quote_ident(&staging)
        ))?;
        Ok(())
    })();
    let dropped = connection.execute_batch(&format!(
        "DROP TABLE IF EXISTS main.{}",
        quote_ident(&staging)
    ));
    result?;
    dropped?;
    Ok(())
}

/// Converts a weight matrix into a `period, rep_period, weight` table of its
/// stored entries, sorted by period and representative (`weight_matrix_to_df`).
pub fn weight_matrix_to_df(weights: &WeightMatrix) -> DataTable {
    let entries = weights.entries();
    let mut table = DataTable::new();
    table
        .push_column(
            "period",
            entries.iter().map(|e| Cell::Int(e.0 as i64 + 1)).collect(),
        )
        .expect("fresh table");
    table
        .push_column(
            "rep_period",
            entries.iter().map(|e| Cell::Int(e.1 as i64 + 1)).collect(),
        )
        .expect("fresh table");
    table
        .push_column("weight", entries.iter().map(|e| Cell::Float(e.2)).collect())
        .expect("fresh table");
    table
}

fn period_durations(
    aux: &AuxiliaryClusteringData,
    n_periods: usize,
    includes_incomplete_last_period: bool,
) -> Vec<Cell> {
    let mut durations = vec![Cell::Int(aux.period_duration); n_periods];
    if includes_incomplete_last_period
        && n_periods > 0
        && aux.last_period_duration != aux.period_duration
    {
        durations[n_periods - 1] = Cell::Int(aux.last_period_duration);
    }
    durations
}

fn schema_prefix(connection: &Connection, database_schema: &str) -> Result<String> {
    if database_schema.is_empty() {
        return Ok(String::new());
    }
    connection.execute_batch(&format!("CREATE SCHEMA IF NOT EXISTS {database_schema}"))?;
    Ok(format!("{database_schema}."))
}

fn aux_of(result: &ClusteringResult) -> Result<&AuxiliaryClusteringData> {
    result
        .auxiliary_data
        .as_ref()
        .ok_or_else(|| Error::Argument("The clustering result has no auxiliary data".to_string()))
}

fn write_four_tables(
    connection: &Connection,
    prefix: &str,
    tables: [&DataTable; 4],
    types: &ColumnTypes,
) -> Result<()> {
    let names = [
        "profiles_rep_periods",
        "rep_periods_mapping",
        "rep_periods_data",
        "timeframe_data",
    ];
    for (name, table) in names.iter().zip(tables) {
        write_table(connection, prefix, name, table, types)?;
    }
    Ok(())
}

/// Writes a single clustering result to the tables `profiles_rep_periods`,
/// `rep_periods_mapping`, `rep_periods_data` and `timeframe_data`
/// (`write_clustering_result_to_tables(connection, clustering_result)`).
pub fn write_clustering_result_to_tables(
    connection: &Connection,
    clustering_result: &ClusteringResult,
    database_schema: &str,
) -> Result<()> {
    let prefix = schema_prefix(connection, database_schema)?;
    let aux = aux_of(clustering_result)?;
    let w = &clustering_result.weight_matrix;
    let mapping = weight_matrix_to_df(w);
    let includes = w.nrows() == aux.n_periods;
    let num_rep_periods = w.ncols();
    let rp_data = DataTable::from_columns([
        (
            "rep_period",
            (1..=num_rep_periods).map(|i| Cell::Int(i as i64)).collect(),
        ),
        (
            "num_timesteps",
            period_durations(aux, num_rep_periods, includes),
        ),
        ("resolution", vec![Cell::Float(1.0); num_rep_periods]),
    ])?;
    let num_periods = w.nrows();
    let timeframe = DataTable::from_columns([
        (
            "period",
            (1..=num_periods).map(|i| Cell::Int(i as i64)).collect(),
        ),
        (
            "num_timesteps",
            period_durations(aux, num_periods, includes),
        ),
    ])?;
    write_four_tables(
        connection,
        &prefix,
        [&clustering_result.profiles, &mapping, &rp_data, &timeframe],
        &ColumnTypes::new(),
    )
}

/// `vcat(dfs...; cols = :union)`.
fn vcat_union(dfs: &[DataTable]) -> Result<DataTable> {
    let mut names: Vec<String> = Vec::new();
    for df in dfs {
        for n in df.names() {
            if !names.contains(n) {
                names.push(n.clone());
            }
        }
    }
    let mut out = DataTable::new();
    for n in &names {
        let mut col = Vec::new();
        for df in dfs {
            match df.column(n) {
                Some(c) => col.extend_from_slice(c),
                None => col.extend(std::iter::repeat_n(Cell::Null, df.nrows())),
            }
        }
        out.push_column(n.clone(), col)?;
    }
    Ok(out)
}

fn insert_group_key(df: &mut DataTable, key: &[(String, Cell)]) -> Result<()> {
    let n = df.nrows();
    for (col, value) in key {
        df.insert_column(0, col.clone(), vec![value.clone(); n])?;
    }
    Ok(())
}

fn shift_rep_period(df: &mut DataTable, offset: usize) -> Result<()> {
    if let Some(col) = df.column_mut("rep_period") {
        for c in col.iter_mut() {
            let v = c.as_i64().ok_or_else(|| {
                Error::Argument(format!("rep_period must be an integer, found `{c}`"))
            })?;
            *c = Cell::Int(v + offset as i64);
        }
    }
    Ok(())
}

/// Builds the four output tables of a grouped clustering
/// (`_combine_group_profiles`, `_combine_weight_matrices`,
/// `_combine_rep_periods_data`, `_combine_timeframe_data`).
pub fn combine_group_results(
    results: &[GroupClusteringResult],
    n_rp: usize,
    layout: &ProfilesTableLayout,
) -> Result<[DataTable; 4]> {
    let mut profiles = Vec::new();
    let mut mappings = Vec::new();
    let mut rp_datas = Vec::new();
    let mut timeframes = Vec::new();
    for (g, group) in results.iter().enumerate() {
        let offset = n_rp * g;
        let result = &group.result;
        let aux = aux_of(result)?;
        let meta = &group.metadata;

        let mut df = result.profiles.clone();
        if !df.is_empty() {
            shift_rep_period(&mut df, offset)?;
        }
        profiles.push(df);

        let mut df = weight_matrix_to_df(&result.weight_matrix);
        shift_rep_period(&mut df, offset)?;
        let periods: Vec<usize> = df
            .column("period")
            .expect("period column")
            .iter()
            .map(|c| c.as_i64().expect("integer") as usize)
            .collect();
        let num_periods = meta.num_periods.max(1);
        let cross_idx: Vec<usize> = periods.iter().map(|p| (p - 1) / num_periods).collect();
        for col in &layout.cols_to_crossby {
            let values = cross_idx
                .iter()
                .map(|&i| {
                    meta.cross_values_list
                        .get(i)
                        .and_then(|cv| cv.iter().find(|(n, _)| n == col))
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| {
                            Error::Argument(format!(
                                "no cross-by value of column `{col}` for cross group {}",
                                i + 1
                            ))
                        })
                })
                .collect::<Result<Vec<_>>>()?;
            df.set_column(col, values)?;
        }
        insert_group_key(&mut df, &group.key)?;
        df.set_column(
            "period",
            periods
                .iter()
                .map(|p| Cell::Int(((p - 1) % num_periods + 1) as i64))
                .collect(),
        )?;
        if !df.is_empty() {
            mappings.push(df);
        }

        let includes = result.weight_matrix.nrows() == aux.n_periods;
        let mut df = DataTable::from_columns([
            (
                "rep_period",
                (1 + offset..=n_rp + offset)
                    .map(|i| Cell::Int(i as i64))
                    .collect(),
            ),
            ("num_timesteps", period_durations(aux, n_rp, includes)),
            ("resolution", vec![Cell::Float(1.0); n_rp]),
        ])?;
        insert_group_key(&mut df, &group.key)?;
        if !df.is_empty() {
            rp_datas.push(df);
        }

        let mut year_values: Vec<Cell> = Vec::new();
        if let Some((_, v)) = group.key.iter().find(|(n, _)| *n == layout.year) {
            year_values.push(v.clone());
        } else {
            for cross_values in &meta.cross_values_list {
                if let Some((_, v)) = cross_values.iter().find(|(n, _)| *n == layout.year) {
                    if !year_values.contains(v) {
                        year_values.push(v.clone());
                    }
                }
            }
        }
        let durations = period_durations(aux, meta.num_periods, includes);
        let period_values: Vec<Cell> = (1..=meta.num_periods)
            .map(|i| Cell::Int(i as i64))
            .collect();
        let mut rows = Vec::new();
        if year_values.is_empty() {
            rows.push(DataTable::from_columns([
                (layout.period.clone(), period_values.clone()),
                ("num_timesteps".to_string(), durations.clone()),
            ])?);
        } else {
            for year in year_values {
                rows.push(DataTable::from_columns([
                    (layout.year.clone(), vec![year; meta.num_periods]),
                    (layout.period.clone(), period_values.clone()),
                    ("num_timesteps".to_string(), durations.clone()),
                ])?);
            }
        }
        let df = vcat_union(&rows)?;
        if !df.is_empty() {
            timeframes.push(df);
        }
    }
    let timeframe = vcat_union(&timeframes)?;
    let all: Vec<usize> = (0..timeframe.ncols()).collect();
    let mut seen = HashSet::new();
    let unique_rows: Vec<usize> = (0..timeframe.nrows())
        .filter(|&r| seen.insert(timeframe.row_values(r, &all)))
        .collect();
    Ok([
        vcat_union(&profiles)?,
        vcat_union(&mappings)?,
        vcat_union(&rp_datas)?,
        timeframe.take_rows(&unique_rows),
    ])
}

/// Writes grouped clustering results (as returned by [`crate::cluster`]) to the
/// four output tables, offsetting representative period numbers per group.
pub fn write_grouped_clustering_result_to_tables(
    connection: &Connection,
    results: &[GroupClusteringResult],
    n_rp: usize,
    database_schema: &str,
    layout: &ProfilesTableLayout,
) -> Result<()> {
    write_grouped_with_types(
        connection,
        results,
        n_rp,
        database_schema,
        layout,
        &ColumnTypes::new(),
    )
}

pub(crate) fn write_grouped_with_types(
    connection: &Connection,
    results: &[GroupClusteringResult],
    n_rp: usize,
    database_schema: &str,
    layout: &ProfilesTableLayout,
    input_types: &ColumnTypes,
) -> Result<()> {
    let prefix = schema_prefix(connection, database_schema)?;
    let tables = combine_group_results(results, n_rp, layout)?;
    let mut types = input_types.clone();
    for fixed in [&layout.period, &layout.timestep, &layout.value] {
        types.remove(fixed.as_str());
    }
    for fixed in [
        "rep_period",
        "period",
        "weight",
        "num_timesteps",
        "resolution",
    ] {
        types.remove(fixed);
    }
    write_four_tables(
        connection,
        &prefix,
        [&tables[0], &tables[1], &tables[2], &tables[3]],
        &types,
    )
}
