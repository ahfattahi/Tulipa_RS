//! Port of `src/cluster.jl` of TulipaClustering.jl 0.5.3 (including
//! `greedy_convex_hull`).

use std::collections::HashMap;

use crate::distances::{jmin, Distance};
use crate::error::{Error, Result};
use crate::kmedoids::julia_argmax;
use crate::linalg::pinv;
use crate::matrix::Matrix;
use crate::profiles_table_layout::ProfilesTableLayout;
use crate::structures::AuxiliaryClusteringData;
use crate::table::{Cell, DataTable};
use crate::weight_fitting::{
    project_onto_simplex, projected_subgradient_descent, SubgradientParams,
};

pub(crate) fn int_values(table: &DataTable, column: &str) -> Result<Vec<i64>> {
    let col = table.column(column).ok_or_else(|| {
        Error::Argument(format!("column name :{column} not found in the data frame"))
    })?;
    col.iter()
        .map(|c| {
            c.as_i64().ok_or_else(|| {
                Error::Argument(format!(
                    "Column `{column}` must contain integer values, found `{c}`"
                ))
            })
        })
        .collect()
}

pub(crate) fn max_of(values: &[i64]) -> Result<i64> {
    values.iter().copied().max().ok_or_else(|| {
        Error::Argument("reducing over an empty collection is not allowed".to_string())
    })
}

/// Combines per-period time steps into a single global time step (`combine_periods!`).
pub fn combine_periods(df: &mut DataTable, layout: &ProfilesTableLayout) -> Result<()> {
    if !df.has_column(&layout.timestep) {
        return Err(Error::Domain(format!(
            "DataFrame does not contain a column {}",
            layout.timestep
        )));
    }
    if !df.has_column(&layout.period) {
        return Ok(());
    }
    let timesteps = int_values(df, &layout.timestep)?;
    let periods = int_values(df, &layout.period)?;
    if timesteps.is_empty() {
        df.remove_column(&layout.period);
        return Ok(());
    }
    let max_t = max_of(&timesteps)?;
    let combined = periods
        .iter()
        .zip(&timesteps)
        .map(|(p, t)| Cell::Int((p - 1) * max_t + t))
        .collect();
    df.set_column(&layout.timestep, combined)?;
    df.remove_column(&layout.period);
    Ok(())
}

/// Splits the time step column into periods of `period_duration` time steps
/// (`split_into_periods!`). `None` puts all time steps into period 1.
pub fn split_into_periods(
    df: &mut DataTable,
    period_duration: Option<i64>,
    layout: &ProfilesTableLayout,
) -> Result<()> {
    combine_periods(df, layout)?;
    match period_duration {
        None => {
            let n = df.nrows();
            df.insert_column(0, layout.period.clone(), vec![Cell::Int(1); n])?;
        }
        Some(duration) => {
            if duration == 0 {
                return Err(Error::Domain(
                    "DivideError: integer division error".to_string(),
                ));
            }
            let timesteps = int_values(df, &layout.timestep)?;
            let (periods, steps): (Vec<Cell>, Vec<Cell>) = timesteps
                .iter()
                .map(|&t| {
                    let p = (t - 1).div_euclid(duration) + 1;
                    (Cell::Int(p), Cell::Int(t - (p - 1) * duration))
                })
                .unzip();
            df.set_column(&layout.period, periods)?;
            df.set_column(&layout.timestep, steps)?;
        }
    }
    df.move_to_front(&[layout.period.clone(), layout.timestep.clone()]);
    Ok(())
}

/// Checks the required columns and returns the key columns
/// (`validate_df_and_find_key_columns`).
pub fn validate_df_and_find_key_columns(
    df: &DataTable,
    layout: &ProfilesTableLayout,
) -> Result<Vec<String>> {
    if !df.has_column(&layout.timestep) || !df.has_column(&layout.value) {
        return Err(Error::Domain(format!(
            "DataFrame must contain columns `{}` and `{}`",
            layout.timestep, layout.value
        )));
    }
    if !df.has_column(&layout.period) {
        return Err(Error::Domain(format!(
            "DataFrame must contain column `{}`; call split_into_periods! to split it into periods.",
            layout.period
        )));
    }
    Ok(df
        .names()
        .iter()
        .filter(|c| **c != layout.period && **c != layout.value)
        .cloned()
        .collect())
}

/// Computes auxiliary data of the clustering data (`find_auxiliary_data`).
pub fn find_auxiliary_data(
    clustering_data: &DataTable,
    layout: &ProfilesTableLayout,
) -> Result<AuxiliaryClusteringData> {
    let key_columns = validate_df_and_find_key_columns(clustering_data, layout)?;
    let periods = int_values(clustering_data, &layout.period)?;
    let timesteps = int_values(clustering_data, &layout.timestep)?;
    let n_periods = max_of(&periods)?;
    if n_periods < 1 {
        return Err(Error::Domain(format!(
            "Column `{}` must contain positive period numbers",
            layout.period
        )));
    }
    let period_duration = max_of(&timesteps)?;
    let last: Vec<i64> = periods
        .iter()
        .zip(&timesteps)
        .filter(|(p, _)| **p == n_periods)
        .map(|(_, t)| *t)
        .collect();
    let last_period_duration = max_of(&last)?;
    Ok(AuxiliaryClusteringData {
        key_columns,
        period_duration,
        last_period_duration,
        n_periods: n_periods as usize,
        medoids: None,
    })
}

/// Weights of complete and incomplete periods (`find_period_weights`).
pub fn find_period_weights(
    period_duration: i64,
    last_period_duration: i64,
    n_periods: usize,
    drop_incomplete_periods: bool,
) -> (f64, Option<f64>) {
    if last_period_duration == period_duration {
        (1.0, None)
    } else if drop_incomplete_periods {
        let full_period_timesteps = period_duration * (n_periods as i64 - 1);
        let total_timesteps = full_period_timesteps + last_period_duration;
        (total_timesteps as f64 / full_period_timesteps as f64, None)
    } else {
        (1.0, Some(1.0))
    }
}

/// Converts a long table to a matrix with one column per period and one row per
/// key (`df_to_matrix_and_keys`). Rows follow the first appearance of the keys,
/// columns are sorted by period.
pub fn df_to_matrix_and_keys(
    df: &DataTable,
    key_columns: &[String],
    layout: &ProfilesTableLayout,
) -> Result<(Matrix, DataTable)> {
    let key_idx: Vec<usize> = key_columns
        .iter()
        .map(|c| {
            df.column_index(c).ok_or_else(|| {
                Error::Argument(format!("column name :{c} not found in the data frame"))
            })
        })
        .collect::<Result<_>>()?;
    let periods = int_values(df, &layout.period)?;
    let values = df.column(&layout.value).ok_or_else(|| {
        Error::Argument(format!(
            "column name :{} not found in the data frame",
            layout.value
        ))
    })?;
    let mut period_list: Vec<i64> = periods.clone();
    period_list.sort_unstable();
    period_list.dedup();
    let period_pos: HashMap<i64, usize> = period_list
        .iter()
        .enumerate()
        .map(|(i, p)| (*p, i))
        .collect();

    let mut key_rows: HashMap<Vec<Cell>, usize> = HashMap::new();
    let mut first_rows: Vec<usize> = Vec::new();
    let mut entries: Vec<(usize, usize, f64)> = Vec::with_capacity(df.nrows());
    for r in 0..df.nrows() {
        let key = df.row_values(r, &key_idx);
        let row = match key_rows.get(&key) {
            Some(&i) => i,
            None => {
                key_rows.insert(key, first_rows.len());
                first_rows.push(r);
                first_rows.len() - 1
            }
        };
        let v = values[r].as_f64().ok_or_else(|| {
            Error::Argument(format!(
                "Column `{}` must contain numeric non-missing values, found `{}`",
                layout.value, values[r]
            ))
        })?;
        entries.push((row, period_pos[&periods[r]], v));
    }
    let nrows = first_rows.len();
    let ncols = period_list.len();
    let mut matrix = Matrix::zeros(nrows, ncols);
    let mut filled = vec![false; nrows * ncols];
    for (i, j, v) in entries {
        if filled[j * nrows + i] {
            return Err(Error::Argument(
                "Duplicate entries in unstack: the key columns do not identify rows uniquely"
                    .to_string(),
            ));
        }
        filled[j * nrows + i] = true;
        matrix.set(i, j, v);
    }
    if filled.iter().any(|f| !f) {
        return Err(Error::Argument(
            "Missing values in the unstacked data: every key must be present in every period"
                .to_string(),
        ));
    }
    let keys = df.select(&key_columns.iter().map(String::as_str).collect::<Vec<_>>())?;
    Ok((matrix, keys.take_rows(&first_rows)))
}

/// Converts a matrix with one column per representative period back to a long
/// table (`matrix_and_keys_to_df`): columns `rep_period`, timestep, other keys, value.
pub fn matrix_and_keys_to_df(
    matrix: &Matrix,
    keys: &DataTable,
    layout: &ProfilesTableLayout,
) -> Result<DataTable> {
    let nk = keys.nrows();
    let n = matrix.ncols();
    if nk != matrix.nrows() {
        return Err(Error::Argument(format!(
            "DimensionMismatch: the number of keys ({nk}) differs from the number of matrix rows ({})",
            matrix.nrows()
        )));
    }
    if !keys.has_column(&layout.timestep) {
        return Err(Error::Argument(format!(
            "column name :{} not found in the data frame",
            layout.timestep
        )));
    }
    let mut out = DataTable::new();
    out.push_column(
        "rep_period",
        (1..=n)
            .flat_map(|j| std::iter::repeat_n(Cell::Int(j as i64), nk))
            .collect(),
    )?;
    let mut ordered: Vec<&String> = vec![&layout.timestep];
    ordered.extend(keys.names().iter().filter(|c| **c != layout.timestep));
    for name in ordered {
        let col = keys.column(name).expect("column exists");
        out.push_column(
            name.clone(),
            (0..n).flat_map(|_| col.iter().cloned()).collect(),
        )?;
    }
    out.push_column(
        layout.value.clone(),
        matrix.as_slice().iter().map(|v| Cell::Float(*v)).collect(),
    )?;
    Ok(out)
}

/// Validates initial representatives against the clustering data
/// (`validate_initial_representatives`).
pub fn validate_initial_representatives(
    initial_representatives: &DataTable,
    clustering_data: &DataTable,
    aux_clustering: &AuxiliaryClusteringData,
    last_period_excluded: bool,
    n_rp: usize,
    layout: &ProfilesTableLayout,
) -> Result<()> {
    let aux_initial = find_auxiliary_data(initial_representatives, layout)?;
    if aux_clustering.key_columns != aux_initial.key_columns {
        return Err(Error::Argument(format!(
            "Key columns of initial represenatives do not match clustering data\nExpected was: {} \nFound was: {}",
            symbol_list(&aux_clustering.key_columns),
            symbol_list(&aux_initial.key_columns)
        )));
    }
    if aux_initial.last_period_duration != aux_clustering.period_duration {
        return Err(Error::Argument(
            "Initial representatives have an incomplete last period, which is not allowed"
                .to_string(),
        ));
    }
    let more_keys_initial = antijoin_count(
        initial_representatives,
        clustering_data,
        &aux_clustering.key_columns,
    )?;
    let more_keys_clustering = antijoin_count(
        clustering_data,
        initial_representatives,
        &aux_clustering.key_columns,
    )?;
    if more_keys_initial > 0 || more_keys_clustering > 0 {
        return Err(Error::Argument(format!(
            "Initial representatives and clustering data do not have the same keys\nThere are {more_keys_initial} extra keys in initial representatives\nand {more_keys_clustering} extra keys in clustering data."
        )));
    }
    let required = aux_initial.n_periods + usize::from(last_period_excluded);
    if n_rp < required {
        return Err(Error::Argument(format!(
            "The number of representative periods is {n_rp} but has to be at least {required}."
        )));
    }
    Ok(())
}

/// Julia's `show` of a `Vector{Symbol}`, e.g. `[:timestep, :a]`.
pub(crate) fn symbol_list(cols: &[String]) -> String {
    let inner: Vec<String> = cols.iter().map(|c| format!(":{c}")).collect();
    format!("[{}]", inner.join(", "))
}

fn antijoin_count(left: &DataTable, right: &DataTable, on: &[String]) -> Result<usize> {
    let idx = |t: &DataTable| -> Result<Vec<usize>> {
        on.iter()
            .map(|c| {
                t.column_index(c).ok_or_else(|| {
                    Error::Argument(format!("column name :{c} not found in the data frame"))
                })
            })
            .collect()
    };
    let (li, ri) = (idx(left)?, idx(right)?);
    let right_keys: std::collections::HashSet<Vec<Cell>> = (0..right.nrows())
        .map(|r| right.row_values(r, &ri))
        .collect();
    Ok((0..left.nrows())
        .filter(|&r| !right_keys.contains(&left.row_values(r, &li)))
        .count())
}

/// Greedily selects `n_points` columns of `matrix` spanning a hull of the data.
///
/// At each step the column furthest away from the hull of the already selected
/// columns is added. `initial_indices` (1-based) are always part of the hull; if
/// absent, the first point is the column furthest from `mean_vector` (or from
/// the mean of all columns). Returns 1-based column indices.
pub fn greedy_convex_hull(
    matrix: &Matrix,
    n_points: usize,
    distance: Distance,
    initial_indices: Option<Vec<usize>>,
    mean_vector: Option<Vec<f64>>,
    params: &SubgradientParams,
    heuristic_distance: bool,
) -> Result<Vec<usize>> {
    let initial_indices = match initial_indices {
        Some(i) => i,
        None => {
            let mean_vector = mean_vector.unwrap_or_else(|| matrix.row_means());
            let distances_from_mean: Vec<f64> = (0..matrix.ncols())
                .map(|j| distance.evaluate(&mean_vector, matrix.col(j)))
                .collect();
            if distances_from_mean.is_empty() {
                return Err(Error::Argument("collection must be non-empty".to_string()));
            }
            vec![julia_argmax(&distances_from_mean) + 1]
        }
    };
    if initial_indices.len() >= n_points {
        return Ok(initial_indices[..n_points].to_vec());
    }
    if let Some(&bad) = initial_indices
        .iter()
        .find(|&&i| i < 1 || i > matrix.ncols())
    {
        return Err(Error::Argument(format!(
            "Initial hull index {bad} is out of bounds"
        )));
    }

    let mut hull_indices = initial_indices;
    let mut distances_cache = vec![f64::INFINITY; matrix.ncols()];
    let starting_index = hull_indices.len() + 1;

    for _ in starting_index..=n_points {
        let mut max_distance = f64::NEG_INFINITY;
        let mut furthest_vector_index: Option<usize> = None;
        let zero_based: Vec<usize> = hull_indices.iter().map(|i| i - 1).collect();
        let hull_matrix = matrix.select_columns(&zero_based);
        let projection_matrix = pinv(&hull_matrix);
        let last_added = *hull_indices.last().expect("hull is non-empty") - 1;
        for column_index in 0..matrix.ncols() {
            if hull_indices.contains(&(column_index + 1)) {
                continue;
            }
            let last_added_vector = matrix.col(last_added);
            let target_vector = matrix.col(column_index);
            let cached_distance = distances_cache[column_index];
            if cached_distance <= max_distance {
                continue;
            }
            let project_distance = || {
                let subgradient = |x: &[f64]| {
                    let mut r = hull_matrix.mul_vec(x);
                    for (ri, ti) in r.iter_mut().zip(target_vector) {
                        *ri -= ti;
                    }
                    hull_matrix.tmul_vec(&r)
                };
                let x0 = projection_matrix.mul_vec(target_vector);
                let x =
                    projected_subgradient_descent(&x0, subgradient, project_onto_simplex, params);
                let projected_target = hull_matrix.mul_vec(&x);
                distance.evaluate(&projected_target, target_vector)
            };
            let d_min;
            if heuristic_distance {
                let d_temp = distance.evaluate(target_vector, last_added_vector);
                if d_temp >= cached_distance {
                    d_min = cached_distance;
                } else {
                    let d = project_distance();
                    d_min = jmin(d, d_temp);
                    distances_cache[column_index] = d_min;
                }
            } else {
                let d = project_distance();
                d_min = jmin(d, cached_distance);
                distances_cache[column_index] = d_min;
            }
            if d_min > max_distance {
                max_distance = d_min;
                furthest_vector_index = Some(column_index + 1);
            }
        }
        match furthest_vector_index {
            Some(i) => hull_indices.push(i),
            None => return Err(Error::Argument("Point not found".to_string())),
        }
    }
    Ok(hull_indices)
}
