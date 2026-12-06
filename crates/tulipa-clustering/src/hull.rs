//! Greedy convex hull (`greedy_convex_hull` of TulipaClustering.jl).

use crate::distances::{jmin, Distance};
use crate::error::{Error, Result};
use crate::kmedoids::julia_argmax;
use crate::linalg::pinv;
use crate::matrix::Matrix;
use crate::weight_fitting::{
    project_onto_simplex, projected_subgradient_descent, SubgradientParams,
};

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
