//! Port of `src/find-representative-periods.jl` of TulipaClustering.jl 0.5.3.

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use crate::cluster::{
    df_to_matrix_and_keys, find_auxiliary_data, find_period_weights, greedy_convex_hull,
    int_values, matrix_and_keys_to_df, max_of, validate_initial_representatives,
};
use crate::distances::Distance;
use crate::error::{Error, Result};
use crate::kmeans::{kmeans, KMEANS_DEFAULT_MAXITER, KMEANS_DEFAULT_TOL};
use crate::kmedoids::{julia_argmin, kmedoids, KMEDOIDS_DEFAULT_MAXITER, KMEDOIDS_DEFAULT_TOL};
use crate::matrix::{Matrix, WeightMatrix};
use crate::profiles_table_layout::ProfilesTableLayout;
use crate::rng::Rng;
use crate::seeding::SeedingInit;
use crate::structures::*;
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
