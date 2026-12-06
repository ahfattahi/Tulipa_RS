//! Port of the upstream `test/utils.jl` plus shared test helpers.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use duckdb::Connection;
use tulipa_clustering::{Cell, DataTable, ProfilesTableLayout};

pub fn ints(values: &[i64]) -> Vec<Cell> {
    values.iter().map(|v| Cell::Int(*v)).collect()
}

pub fn floats(values: &[f64]) -> Vec<Cell> {
    values.iter().map(|v| Cell::Float(*v)).collect()
}

pub fn strs(values: &[&str]) -> Vec<Cell> {
    values.iter().map(|v| Cell::Text(v.to_string())).collect()
}

pub fn range(from: i64, to: i64) -> Vec<i64> {
    (from..=to).collect()
}

/// `repeat(v; inner, outer)` of Julia.
pub fn repeat<T: Clone>(values: &[T], inner: usize, outer: usize) -> Vec<T> {
    let mut out = Vec::new();
    for _ in 0..outer {
        for v in values {
            for _ in 0..inner {
                out.push(v.clone());
            }
        }
    }
    out
}

pub fn table(columns: Vec<(&str, Vec<Cell>)>) -> DataTable {
    DataTable::from_columns(columns).unwrap()
}

pub fn int_column(table: &DataTable, name: &str) -> Vec<i64> {
    table
        .column(name)
        .unwrap()
        .iter()
        .map(|c| c.as_i64().unwrap())
        .collect()
}

pub fn float_column(table: &DataTable, name: &str) -> Vec<f64> {
    table
        .column(name)
        .unwrap()
        .iter()
        .map(|c| c.as_f64().unwrap())
        .collect()
}

pub fn approx_eq(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| (x - y).abs() <= 1e-8 * (1.0 + x.abs().max(y.abs())))
}

/// Port of `_new_connection` from the upstream `test/utils.jl`.
pub fn new_connection(
    year: i64,
    profile_names: &[&str],
    num_timesteps: usize,
    database_schema: &str,
    layout: &ProfilesTableLayout,
) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    let names: Vec<String> = profile_names.iter().map(|n| format!("'{n}'")).collect();
    let mut prefix = String::new();
    if !database_schema.is_empty() {
        connection
            .execute_batch(&format!("CREATE SCHEMA {database_schema}"))
            .unwrap();
        prefix = format!("{database_schema}.");
    }
    connection
        .execute_batch(&format!(
            "CREATE TABLE {prefix}profiles AS
            SELECT
              {year} AS {y},
              {pn} AS {pn},
              i AS {ts},
              i * 3.14 AS {v},
            FROM generate_series(1, {num_timesteps}) AS s(i)
            CROSS JOIN (
              SELECT unnest([{names}]) AS {pn},
            )",
            y = layout.year,
            pn = layout.profile_name,
            ts = layout.timestep,
            v = layout.value,
            names = names.join(", "),
        ))
        .unwrap();
    connection
}

pub fn default_connection() -> Connection {
    new_connection(
        1982,
        &["name001", "name002"],
        24,
        "",
        &ProfilesTableLayout::default(),
    )
}

/// Port of `_new_connection_multi_scenario_year` from the upstream `test/utils.jl`.
pub fn new_connection_multi_scenario_year(
    profile_names: &[&str],
    num_timesteps: usize,
    years: &[i64],
    scenarios: &[i64],
    layout: &ProfilesTableLayout,
) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    let names: Vec<String> = profile_names.iter().map(|n| format!("'{n}'")).collect();
    let years: Vec<String> = years.iter().map(i64::to_string).collect();
    let scenarios: Vec<String> = scenarios.iter().map(i64::to_string).collect();
    connection
        .execute_batch(&format!(
            "CREATE TABLE profiles AS
            SELECT
              {y} AS {y},
              {s} AS {s},
              {pn} AS {pn},
              i AS {ts},
              (i * 3.14 + {y} * 0.1 + {s} * 0.01) AS {v},
            FROM generate_series(1, {num_timesteps}) AS s(i)
            CROSS JOIN (SELECT unnest([{names}]) AS {pn})
            CROSS JOIN (SELECT unnest([{years}]) AS {y})
            CROSS JOIN (SELECT unnest([{scenarios}]) AS {s})",
            y = layout.year,
            s = layout.scenario,
            pn = layout.profile_name,
            ts = layout.timestep,
            v = layout.value,
            names = names.join(", "),
            years = years.join(", "),
            scenarios = scenarios.join(", "),
        ))
        .unwrap();
    connection
}

/// The crate's `tests` folder (upstream `test/`), holding `inputs/`.
pub fn inputs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}
