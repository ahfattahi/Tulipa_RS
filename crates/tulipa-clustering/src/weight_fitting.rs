//! Port of `src/weight_fitting.jl` of TulipaClustering.jl 0.5.3 (representative-period weights).

use std::fmt;
use std::str::FromStr;

use crate::distances::jmax;
use crate::error::{Error, Result};
use crate::kmedoids::julia_argmax;
use crate::matrix::{Matrix, WeightMatrix};
use crate::ClusteringResult;

/// Kind of weights fitted to the representative periods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WeightType {
    /// Each period is represented by exactly one representative (`:dirac`).
    #[default]
    Dirac,
    /// Convex combination of representatives (`:convex`).
    Convex,
    /// Non-negative combination (`:conical`).
    Conical,
    /// Non-negative combination with weights summing to at most one (`:conical_bounded`).
    ConicalBounded,
}

impl fmt::Display for WeightType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            WeightType::Dirac => "dirac",
            WeightType::Convex => "convex",
            WeightType::Conical => "conical",
            WeightType::ConicalBounded => "conical_bounded",
        })
    }
}

impl FromStr for WeightType {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s.trim_start_matches(':') {
            "dirac" => WeightType::Dirac,
            "convex" => WeightType::Convex,
            "conical" => WeightType::Conical,
            "conical_bounded" => WeightType::ConicalBounded,
            _ => return Err(Error::Argument("Unsupported weight type.".to_string())),
        })
    }
}

/// Parameters of [`projected_subgradient_descent`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubgradientParams {
    pub niters: usize,
    pub tol: f64,
    pub learning_rate: f64,
    pub adaptive_grad: bool,
}

impl Default for SubgradientParams {
    fn default() -> Self {
        SubgradientParams {
            niters: 100,
            tol: 1e-5,
            learning_rate: 0.001,
            adaptive_grad: false,
        }
    }
}

/// Optional overrides for the weight fitting (Julia `weight_fitting_kwargs`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WeightFittingParams {
    pub niters: Option<usize>,
    pub learning_rate: Option<f64>,
    pub adaptive_grad: Option<bool>,
}

/// Projection onto the unit simplex (Condat's algorithm, as in Julia).
pub fn project_onto_simplex(vector: &[f64]) -> Vec<f64> {
    if vector.len() == 1 {
        return vec![1.0];
    }
    let mut v = vec![vector[0]];
    let mut v_tilde: Vec<f64> = Vec::new();
    let mut rho = vector[0] - 1.0;
    for &y in &vector[1..] {
        if y > rho {
            rho += (y - rho) / (v.len() as f64 + 1.0);
            if rho > y - 1.0 {
                v.push(y);
            } else {
                v_tilde.extend_from_slice(&v);
                v = vec![y];
                rho = y - 1.0;
            }
        }
    }
    for &y in &v_tilde {
        if y > rho {
            v.push(y);
            rho += (y - rho) / v.len() as f64;
        }
    }
    loop {
        let mut length_v = v.len() as f64;
        let mut removed = Vec::new();
        for (i, &y) in v.iter().enumerate() {
            if y <= rho {
                removed.push(i);
                length_v -= 1.0;
                rho += (rho - y) / length_v;
            }
        }
        if removed.is_empty() {
            break;
        }
        let mut k = 0;
        v.retain(|_| {
            let keep = !removed.contains(&k);
            k += 1;
            keep
        });
    }
    vector.iter().map(|x| jmax(x - rho, 0.0)).collect()
}

/// Projection onto the non-negative orthant.
pub fn project_onto_nonnegative_orthant(vector: &[f64]) -> Vec<f64> {
    vector.iter().map(|x| jmax(*x, 0.0)).collect()
}

/// Projection onto the standard basis (one-hot vector of the argmax).
pub fn project_onto_standard_basis(vector: &[f64]) -> Vec<f64> {
    let mut result = vec![0.0; vector.len()];
    if !vector.is_empty() {
        result[julia_argmax(vector)] = 1.0;
    }
    result
}

/// Projected subgradient descent (`projected_subgradient_descent!`).
pub fn projected_subgradient_descent<G, P>(
    x: &[f64],
    mut subgradient: G,
    projection: P,
    params: &SubgradientParams,
) -> Vec<f64>
where
    G: FnMut(&[f64]) -> Vec<f64>,
    P: Fn(&[f64]) -> Vec<f64>,
{
    let mut x = projection(x);
    let mut big_g = vec![0.0; x.len()];
    for _ in 0..params.niters {
        let g = subgradient(&x);
        let y: Vec<f64> = if params.adaptive_grad {
            for (gg, gi) in big_g.iter_mut().zip(&g) {
                *gg += gi * gi;
            }
            x.iter()
                .zip(&g)
                .zip(&big_g)
                .map(|((xi, gi), gg)| xi - (params.learning_rate / (1e-6 + gg.sqrt())) * gi)
                .collect()
        } else {
            x.iter()
                .zip(&g)
                .map(|(xi, gi)| xi - params.learning_rate * gi)
                .collect()
        };
        let x_new = projection(&y);
        let mut diff = f64::NEG_INFINITY;
        for (a, b) in x_new.iter().zip(&x) {
            diff = jmax(diff, (a - b).abs());
        }
        x = x_new;
        if diff <= params.tol {
            break;
        }
    }
    x
}

/// Fits the weights of `weight_matrix` in place (`fit_rep_period_weights!`).
///
/// `clustering_matrix` has one column per period, `rp_matrix` one column per
/// representative period.
pub fn fit_rep_period_weights(
    weight_matrix: &mut WeightMatrix,
    clustering_matrix: &Matrix,
    rp_matrix: &Matrix,
    weight_type: WeightType,
    tol: f64,
    params: &WeightFittingParams,
) -> Result<()> {
    let projection: fn(&[f64]) -> Vec<f64> = match weight_type {
        WeightType::Dirac => project_onto_standard_basis,
        WeightType::Convex | WeightType::ConicalBounded => project_onto_simplex,
        WeightType::Conical => project_onto_nonnegative_orthant,
    };
    let rp = if weight_type == WeightType::ConicalBounded {
        let mut cols: Vec<Vec<f64>> = (0..rp_matrix.ncols())
            .map(|j| rp_matrix.col(j).to_vec())
            .collect();
        cols.push(vec![0.0; rp_matrix.nrows()]);
        Matrix::from_columns(&cols)
    } else {
        rp_matrix.clone()
    };
    let n_periods = clustering_matrix.ncols();
    let n_rp = rp.ncols();
    let sg_params = SubgradientParams {
        niters: params.niters.unwrap_or(100),
        tol: tol * 0.01,
        learning_rate: params.learning_rate.unwrap_or(0.001),
        adaptive_grad: params.adaptive_grad.unwrap_or(false),
    };
    let n_weights = if weight_type == WeightType::ConicalBounded {
        n_rp - 1
    } else {
        n_rp
    };
    if n_weights > weight_matrix.ncols() || n_periods > weight_matrix.nrows() {
        return Err(Error::Argument(format!(
            "weight matrix of size ({}, {}) is too small for {} periods and {} representatives",
            weight_matrix.nrows(),
            weight_matrix.ncols(),
            n_periods,
            n_weights
        )));
    }
    for period in 0..n_periods {
        let target = clustering_matrix.col(period);
        let subgradient = |x: &[f64]| {
            let mut r = rp.mul_vec(x);
            for (ri, ti) in r.iter_mut().zip(target) {
                *ri -= ti;
            }
            rp.tmul_vec(&r)
        };
        let mut x0: Vec<f64> = (0..n_weights)
            .map(|j| weight_matrix.get(period, j))
            .collect();
        if weight_type == WeightType::ConicalBounded {
            x0.push(0.0);
        }
        let mut x = projected_subgradient_descent(&x0, subgradient, projection, &sg_params);
        for v in x.iter_mut() {
            if *v < tol {
                *v = 0.0;
            }
        }
        if matches!(weight_type, WeightType::Convex | WeightType::ConicalBounded) {
            let sum_x: f64 = x.iter().sum();
            if sum_x > 0.0 && (weight_type == WeightType::Convex || sum_x > 1.0) {
                x.iter_mut().for_each(|v| *v /= sum_x);
            }
        }
        if weight_type == WeightType::ConicalBounded {
            x.pop();
        }
        weight_matrix.set_row_prefix(period, &x);
    }
    Ok(())
}

/// Fits the weights of a clustering result in place.
pub fn fit_rep_period_weights_for_result(
    clustering_result: &mut ClusteringResult,
    weight_type: WeightType,
    tol: f64,
    params: &WeightFittingParams,
) -> Result<()> {
    let clustering_matrix = clustering_result
        .clustering_matrix
        .as_ref()
        .ok_or_else(|| {
            Error::Argument("The clustering result has no clustering matrix".to_string())
        })?;
    let rp_matrix = clustering_result.rp_matrix.as_ref().ok_or_else(|| {
        Error::Argument("The clustering result has no representative period matrix".to_string())
    })?;
    fit_rep_period_weights(
        &mut clustering_result.weight_matrix,
        clustering_matrix,
        rp_matrix,
        weight_type,
        tol,
        params,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-12)
    }

    #[test]
    fn simplex_projection() {
        assert!(approx(&project_onto_simplex(&[1.0, 1.0]), &[0.5, 0.5]));
        assert_eq!(project_onto_simplex(&[3.0]), vec![1.0]);
        assert!(approx(&project_onto_simplex(&[-2.0, 1.0]), &[0.0, 1.0]));
    }

    #[test]
    fn standard_basis_projection() {
        assert_eq!(project_onto_standard_basis(&[1.0, 10.0]), vec![0.0, 1.0]);
        assert_eq!(project_onto_standard_basis(&[10.0, 1.0]), vec![1.0, 0.0]);
        assert_eq!(project_onto_standard_basis(&[-2.0, 1.0]), vec![0.0, 1.0]);
    }

    #[test]
    fn subgradient_descent_hits_max_iterations() {
        let x = projected_subgradient_descent(
            &[100.0, 10.0],
            |x| x.to_vec(),
            project_onto_simplex,
            &SubgradientParams {
                niters: 2,
                tol: 1e-3,
                learning_rate: 100.0,
                adaptive_grad: true,
            },
        );
        assert!(approx(&x, &[1.0, 0.0]));
    }

    #[test]
    fn negative_updates_do_not_stop_early() {
        let x = projected_subgradient_descent(
            &[1.0],
            |_| vec![1.0],
            |x| x.to_vec(),
            &SubgradientParams {
                niters: 2,
                tol: 0.1,
                learning_rate: 0.25,
                adaptive_grad: false,
            },
        );
        assert!(approx(&x, &[0.5]));
    }

    #[test]
    fn unsupported_weight_type() {
        let err = "bad".parse::<WeightType>().unwrap_err();
        assert!(matches!(err, Error::Argument(ref m) if m == "Unsupported weight type."));
    }

    #[test]
    fn zeroed_weights_do_not_become_nan() {
        for weight_type in [WeightType::Convex, WeightType::ConicalBounded] {
            let mut w = WeightMatrix::dense(&Matrix::from_rows(&[vec![0.5, 0.5]]));
            fit_rep_period_weights(
                &mut w,
                &Matrix::zeros(2, 1),
                &Matrix::zeros(2, 2),
                weight_type,
                1.0,
                &WeightFittingParams {
                    niters: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(!w.to_dense().as_slice().iter().any(|v| v.is_nan()));
        }
    }
}
