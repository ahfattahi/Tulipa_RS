//! Finding representative periods (port of `cluster.jl` and
//! `find-representative-periods.jl` of TulipaClustering.jl).

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use crate::distances::Distance;
use crate::error::{Error, Result};
use crate::hull::greedy_convex_hull;
use crate::kmeans::{kmeans, KMEANS_DEFAULT_MAXITER, KMEANS_DEFAULT_TOL};
use crate::kmedoids::{julia_argmin, kmedoids, KMEDOIDS_DEFAULT_MAXITER, KMEDOIDS_DEFAULT_TOL};
use crate::layout::ProfilesTableLayout;
use crate::matrix::{Matrix, WeightMatrix};
use crate::rng::Rng;
use crate::seeding::SeedingInit;
use crate::table::{Cell, DataTable};
use crate::weight_fitting::SubgradientParams;

/// Clustering method used to find representative periods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusteringMethod {
    /// `:k_means` (default of `find_representative_periods`).
    KMeans,
    /// `:k_medoids` (default of `cluster!`).
    KMedoids,
    /// `:convex_hull`.
    ConvexHull,
    /// `:convex_hull_with_null`.
    ConvexHullWithNull,
    /// `:conical_hull`.
    ConicalHull,
}

impl fmt::Display for ClusteringMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ClusteringMethod::KMeans => "k_means",
            ClusteringMethod::KMedoids => "k_medoids",
            ClusteringMethod::ConvexHull => "convex_hull",
            ClusteringMethod::ConvexHullWithNull => "convex_hull_with_null",
            ClusteringMethod::ConicalHull => "conical_hull",
        })
    }
}

impl FromStr for ClusteringMethod {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s.trim_start_matches(':') {
            "k_means" => ClusteringMethod::KMeans,
            "k_medoids" => ClusteringMethod::KMedoids,
            "convex_hull" => ClusteringMethod::ConvexHull,
            "convex_hull_with_null" => ClusteringMethod::ConvexHullWithNull,
            "conical_hull" => ClusteringMethod::ConicalHull,
            _ => {
                return Err(Error::Argument(
                    "Clustering method is not supported".to_string(),
                ))
            }
        })
    }
}

impl ClusteringMethod {
    fn is_partitional(self) -> bool {
        matches!(self, ClusteringMethod::KMeans | ClusteringMethod::KMedoids)
    }
}

/// Keyword arguments forwarded to the clustering algorithm (Julia `kwargs...` /
/// `clustering_kwargs`). `None` means "use the algorithm default".
#[derive(Debug, Clone, PartialEq)]
pub struct ClusteringParams {
    /// Seeding of k-means / k-medoids (`init`); default k-means++.
    /// Use [`SeedingInit::Indices`] for deterministic k-medoids.
    pub init: Option<SeedingInit>,
    /// `maxiter` of k-means (default 100) / k-medoids (default 200).
    pub max_iter: Option<usize>,
    /// `tol` of k-means (1e-6) / k-medoids (1e-8) / hull subgradient descent (1e-5).
    pub tol: Option<f64>,
    /// Seed of the random number generator used by random seedings.
    pub seed: u64,
    /// Hull methods: subgradient descent iterations (default 100).
    pub niters: Option<usize>,
    /// Hull methods: subgradient descent learning rate (default 0.001).
    pub learning_rate: Option<f64>,
    /// Hull methods: AdaGrad step sizes (default false).
    pub adaptive_grad: Option<bool>,
    /// Hull methods: use the distance-caching heuristic (default true).
    pub heuristic_distance: bool,
}

impl Default for ClusteringParams {
    fn default() -> Self {
        ClusteringParams {
            init: None,
            max_iter: None,
            tol: None,
            seed: 42,
            niters: None,
            learning_rate: None,
            adaptive_grad: None,
            heuristic_distance: true,
        }
    }
}

impl ClusteringParams {
    fn subgradient_params(&self) -> SubgradientParams {
        let d = SubgradientParams::default();
        SubgradientParams {
            niters: self.niters.unwrap_or(d.niters),
            tol: self.tol.unwrap_or(d.tol),
            learning_rate: self.learning_rate.unwrap_or(d.learning_rate),
            adaptive_grad: self.adaptive_grad.unwrap_or(d.adaptive_grad),
        }
    }
}

/// Auxiliary information about the clustering data (`AuxiliaryClusteringData`).
#[derive(Debug, Clone, PartialEq)]
pub struct AuxiliaryClusteringData {
    pub key_columns: Vec<String>,
    pub period_duration: i64,
    pub last_period_duration: i64,
    pub n_periods: usize,
    /// 1-based medoid (or hull) period indices, if the method produces them.
    pub medoids: Option<Vec<usize>>,
}

/// Result of [`find_representative_periods`] (`ClusteringResult`).
#[derive(Debug, Clone, PartialEq)]
pub struct ClusteringResult {
    /// Long-format representative period profiles (`rep_period`, keys..., value).
    pub profiles: DataTable,
    /// Weight matrix: one row per period, one column per representative period.
    pub weight_matrix: WeightMatrix,
    pub clustering_matrix: Option<Matrix>,
    pub rp_matrix: Option<Matrix>,
    pub auxiliary_data: Option<AuxiliaryClusteringData>,
}

impl ClusteringResult {
    /// Result with only profiles and weights (`ClusteringResult(profiles, weights)`).
    pub fn new(profiles: DataTable, weight_matrix: WeightMatrix) -> Self {
        ClusteringResult {
            profiles,
            weight_matrix,
            clustering_matrix: None,
            rp_matrix: None,
            auxiliary_data: None,
        }
    }
}

/// Options of [`find_representative_periods`] (Julia keyword arguments).
#[derive(Debug, Clone, PartialEq)]
pub struct FindRepresentativePeriodsOptions {
    pub drop_incomplete_last_period: bool,
    pub method: ClusteringMethod,
    pub distance: Distance,
    /// Initial representatives (long format with a period column); empty = none.
    pub initial_representatives: DataTable,
    pub layout: ProfilesTableLayout,
    pub params: ClusteringParams,
}

impl Default for FindRepresentativePeriodsOptions {
    fn default() -> Self {
        FindRepresentativePeriodsOptions {
            drop_incomplete_last_period: false,
            method: ClusteringMethod::KMeans,
            distance: Distance::SqEuclidean,
            initial_representatives: DataTable::new(),
            layout: ProfilesTableLayout::default(),
            params: ClusteringParams::default(),
        }
    }
}

fn int_values(table: &DataTable, column: &str) -> Result<Vec<i64>> {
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

fn max_of(values: &[i64]) -> Result<i64> {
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

fn filter_periods(df: &DataTable, period_col: &str, max_period: i64) -> Result<DataTable> {
    let periods = int_values(df, period_col)?;
    let mask: Vec<bool> = periods.iter().map(|p| *p <= max_period).collect();
    Ok(df.filter_rows(&mask))
}

/// Finds `n_rp` representative periods of `clustering_data`
/// (`find_representative_periods`).
pub fn find_representative_periods(
    clustering_data: &DataTable,
    n_rp: usize,
    options: &FindRepresentativePeriodsOptions,
) -> Result<ClusteringResult> {
    let layout = &options.layout;
    let method = options.method;
    let distance = options.distance;
    let initial_representatives = &options.initial_representatives;
    let period_col = &layout.period;

    if n_rp < 1 {
        return Err(Error::Argument(format!(
            "The number of representative periods is {n_rp} but has to be at least 1."
        )));
    }
    let mut aux = find_auxiliary_data(clustering_data, layout)?;
    let n_periods = aux.n_periods;
    if n_rp > n_periods {
        return Err(Error::Argument(format!(
            "The number of representative periods exceeds the total number of periods, {n_rp} > {n_periods}."
        )));
    }
    if options.drop_incomplete_last_period && n_rp > n_periods - 1 {
        return Err(Error::Argument(format!(
            "The number of representative periods exceeds the total number of complete periods when dropping the last incomplete period, {n_rp} > {}.",
            n_periods - 1
        )));
    }
    let has_incomplete_last_period = aux.last_period_duration != aux.period_duration;
    let is_last_period_excluded =
        has_incomplete_last_period && !options.drop_incomplete_last_period;
    let n_complete_periods = if has_incomplete_last_period {
        n_periods - 1
    } else {
        n_periods
    };
    let has_init = !initial_representatives.is_empty();
    let i_rp: usize = if has_init {
        validate_initial_representatives(
            initial_representatives,
            clustering_data,
            &aux,
            is_last_period_excluded,
            n_rp,
            layout,
        )?;
        max_of(&int_values(initial_representatives, period_col)?)? as usize
    } else {
        0
    };

    let (complete_period_weight, incomplete_period_weight) = find_period_weights(
        aux.period_duration,
        aux.last_period_duration,
        n_periods,
        options.drop_incomplete_last_period,
    );
    let mut n_rp = n_rp;
    let mut weight_matrix;
    if is_last_period_excluded {
        weight_matrix = WeightMatrix::sparse_zeros(n_periods, n_rp);
        weight_matrix.set(
            n_periods - 1,
            n_rp - 1,
            incomplete_period_weight.expect("incomplete weight exists"),
        );
        n_rp -= 1;
    } else {
        weight_matrix = WeightMatrix::sparse_zeros(n_complete_periods, n_rp);
    }

    // _build_clustering_matrix
    let (clustering_matrix, keys) = if method.is_partitional() && has_init {
        n_rp -= i_rp;
        df_to_matrix_and_keys(
            &filter_periods(clustering_data, period_col, n_complete_periods as i64)?,
            &aux.key_columns,
            layout,
        )?
    } else if !method.is_partitional() && has_init {
        let mut updated = clustering_data.clone();
        let shifted: Vec<Cell> = int_values(&updated, period_col)?
            .iter()
            .map(|p| Cell::Int(p + i_rp as i64))
            .collect();
        updated.set_column(period_col, shifted)?;
        let mut combined = initial_representatives.clone();
        combined.append(&updated)?;
        let max_init = max_of(&int_values(initial_representatives, period_col)?)?;
        df_to_matrix_and_keys(
            &filter_periods(&combined, period_col, n_complete_periods as i64 + max_init)?,
            &aux.key_columns,
            layout,
        )?
    } else {
        df_to_matrix_and_keys(
            &filter_periods(clustering_data, period_col, n_complete_periods as i64)?,
            &aux.key_columns,
            layout,
        )?
    };

    // _compute_representatives_from_matrix
    let mut clustering_matrix = clustering_matrix;
    let params = &options.params;
    let mut rng = Rng::new(params.seed);
    let tail = |m: &Matrix| m.select_columns(&(i_rp..m.ncols()).collect::<Vec<_>>());
    let mut rp_matrix: Option<Matrix> = if n_rp == 0 {
        None
    } else {
        match method {
            ClusteringMethod::KMeans => {
                let result = kmeans(
                    &clustering_matrix,
                    n_rp,
                    params.init.as_ref().unwrap_or(&SeedingInit::Kmpp),
                    params.max_iter.unwrap_or(KMEANS_DEFAULT_MAXITER),
                    params.tol.unwrap_or(KMEANS_DEFAULT_TOL),
                    distance,
                    &mut rng,
                )?;
                Some(result.centers)
            }
            ClusteringMethod::KMedoids => {
                let distance_matrix = distance.pairwise_self(&clustering_matrix);
                let result = kmedoids(
                    &distance_matrix,
                    n_rp,
                    params.init.as_ref().unwrap_or(&SeedingInit::Kmpp),
                    params.max_iter.unwrap_or(KMEDOIDS_DEFAULT_MAXITER),
                    params.tol.unwrap_or(KMEDOIDS_DEFAULT_TOL),
                    &mut rng,
                )?;
                let zero_based: Vec<usize> = result.medoids.iter().map(|m| m - 1).collect();
                aux.medoids = Some(result.medoids);
                Some(clustering_matrix.select_columns(&zero_based))
            }
            ClusteringMethod::ConvexHull => {
                let initial_indices = has_init.then(|| (1..=i_rp).collect());
                let hull = greedy_convex_hull(
                    &clustering_matrix,
                    n_rp,
                    distance,
                    initial_indices,
                    None,
                    &params.subgradient_params(),
                    params.heuristic_distance,
                )?;
                let zero_based: Vec<usize> = hull.iter().map(|m| m - 1).collect();
                let rp = clustering_matrix.select_columns(&zero_based);
                clustering_matrix = tail(&clustering_matrix);
                aux.medoids = Some(hull);
                Some(rp)
            }
            ClusteringMethod::ConvexHullWithNull => {
                let d = clustering_matrix.nrows();
                if clustering_matrix.ncols() == 0 {
                    return Err(Error::Argument("clustering matrix is empty".to_string()));
                }
                if distance
                    .evaluate(&vec![0.0; d], clustering_matrix.col(0))
                    .is_nan()
                {
                    return Err(Error::Argument(
                        "cannot add null to the clustering data because distance to it is undefined"
                            .to_string(),
                    ));
                }
                let mut cols: Vec<Vec<f64>> = vec![vec![0.0; d]];
                cols.extend(
                    (0..clustering_matrix.ncols()).map(|j| clustering_matrix.col(j).to_vec()),
                );
                let matrix =
                    Matrix::from_col_major(d, cols.len(), cols.into_iter().flatten().collect());
                let mut hull = greedy_convex_hull(
                    &matrix,
                    n_rp + 1,
                    distance,
                    Some((1..=i_rp + 1).collect()),
                    None,
                    &params.subgradient_params(),
                    params.heuristic_distance,
                )?;
                hull.remove(0);
                hull.iter_mut().for_each(|h| *h -= 1);
                let zero_based: Vec<usize> = hull.iter().map(|m| m - 1).collect();
                let rp = clustering_matrix.select_columns(&zero_based);
                clustering_matrix = tail(&clustering_matrix);
                aux.medoids = Some(hull);
                Some(rp)
            }
            ClusteringMethod::ConicalHull => {
                let mut normal_vector = clustering_matrix.row_means();
                let norm = normal_vector.iter().map(|v| v * v).sum::<f64>().sqrt();
                normal_vector.iter_mut().for_each(|v| *v /= norm);
                let (d, n) = (clustering_matrix.nrows(), clustering_matrix.ncols());
                let mut projected = Matrix::zeros(d, n);
                for j in 0..n {
                    let col = clustering_matrix.col(j);
                    let coefficient = 1.0
                        / normal_vector
                            .iter()
                            .zip(col)
                            .map(|(a, b)| a * b)
                            .sum::<f64>();
                    for (i, v) in col.iter().enumerate() {
                        projected.set(i, j, v * coefficient);
                    }
                }
                let initial_indices = has_init.then(|| (1..=i_rp).collect());
                let hull = greedy_convex_hull(
                    &projected,
                    n_rp,
                    distance,
                    initial_indices,
                    Some(normal_vector),
                    &params.subgradient_params(),
                    params.heuristic_distance,
                )?;
                let zero_based: Vec<usize> = hull.iter().map(|m| m - 1).collect();
                let rp = clustering_matrix.select_columns(&zero_based);
                clustering_matrix = tail(&clustering_matrix);
                Some(rp)
            }
        }
    };

    // _reinterpret_clustering_results
    let mut rp_df: Option<DataTable> = match &rp_matrix {
        Some(m) => Some(matrix_and_keys_to_df(m, &keys, layout)?),
        None => None,
    };
    if has_init && method.is_partitional() {
        let mut names: Vec<&str> = vec![period_col.as_str()];
        names.extend(aux.key_columns.iter().map(String::as_str));
        names.push(layout.value.as_str());
        let mut to_add = initial_representatives.select(&names)?;
        to_add.rename_column(period_col, "rep_period")?;
        let shifted: Vec<Cell> = int_values(&to_add, "rep_period")?
            .iter()
            .map(|p| Cell::Int(p + n_rp as i64))
            .collect();
        to_add.set_column("rep_period", shifted)?;
        let mut df = match rp_df.take() {
            Some(mut df) => {
                df.append(&to_add)?;
                df
            }
            None => to_add,
        };
        df.rename_column("rep_period", period_col)?;
        let (matrix, rp_keys) = df_to_matrix_and_keys(&df, &aux.key_columns, layout)?;
        rp_matrix = Some(align_rows(&matrix, &rp_keys, &keys)?);
        df.rename_column(period_col, "rep_period")?;
        rp_df = Some(df);
        n_rp += i_rp;
    }

    if let Some(rp) = &rp_matrix {
        let distance_matrix = distance.pairwise(rp, &clustering_matrix);
        for p in 0..distance_matrix.ncols() {
            let column: Vec<f64> = (0..distance_matrix.nrows())
                .map(|i| distance_matrix.get(i, p))
                .collect();
            let assigned = julia_argmin(&column);
            weight_matrix.set(p, assigned, complete_period_weight);
        }
    } else if clustering_matrix.ncols() > 0 {
        return Err(Error::Argument(
            "no representative periods are available to assign the periods to".to_string(),
        ));
    }

    if is_last_period_excluded {
        n_rp += 1;
        let periods = int_values(clustering_data, period_col)?;
        let mask: Vec<bool> = periods.iter().map(|p| *p == n_periods as i64).collect();
        let mut period_df = clustering_data.filter_rows(&mask);
        period_df.set_column(period_col, vec![Cell::Int(n_rp as i64); period_df.nrows()])?;
        let mut names: Vec<&str> = vec![period_col.as_str()];
        names.extend(aux.key_columns.iter().map(String::as_str));
        names.push(layout.value.as_str());
        let mut period_df = period_df.select(&names)?;
        period_df.rename_column(period_col, "rep_period")?;
        match rp_df.as_mut() {
            Some(df) => df.append(&period_df)?,
            None => rp_df = Some(period_df),
        }
        if method == ClusteringMethod::KMedoids {
            aux.medoids
                .get_or_insert_with(Vec::new)
                .push(n_complete_periods + 1);
        }
    }

    Ok(ClusteringResult {
        profiles: rp_df.unwrap_or_default(),
        weight_matrix,
        clustering_matrix: Some(clustering_matrix),
        rp_matrix,
        auxiliary_data: Some(aux),
    })
}

/// Reorders the rows of `matrix` (keyed by `from_keys`) to follow `to_keys`.
fn align_rows(matrix: &Matrix, from_keys: &DataTable, to_keys: &DataTable) -> Result<Matrix> {
    if from_keys.nrows() != to_keys.nrows() {
        return Err(Error::Argument(
            "Initial representatives and clustering data do not have the same keys".to_string(),
        ));
    }
    let all: Vec<usize> = (0..from_keys.ncols()).collect();
    let pos: HashMap<Vec<Cell>, usize> = (0..from_keys.nrows())
        .map(|r| (from_keys.row_values(r, &all), r))
        .collect();
    let to_idx: Vec<usize> = from_keys
        .names()
        .iter()
        .map(|n| to_keys.column_index(n).expect("same key columns"))
        .collect();
    let mut out = Matrix::zeros(matrix.nrows(), matrix.ncols());
    for r in 0..to_keys.nrows() {
        let src = *pos.get(&to_keys.row_values(r, &to_idx)).ok_or_else(|| {
            Error::Argument(
                "Initial representatives and clustering data do not have the same keys".to_string(),
            )
        })?;
        for j in 0..matrix.ncols() {
            out.set(r, j, matrix.get(src, j));
        }
    }
    Ok(out)
}
