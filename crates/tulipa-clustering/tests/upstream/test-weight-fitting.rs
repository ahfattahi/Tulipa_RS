//! Port of the upstream `test/test-weight-fitting.jl` (TulipaClustering.jl 0.5.3).

use super::utils::*;

use duckdb::Connection;
use tulipa_clustering::{
    find_representative_periods, fit_rep_period_weights, fit_rep_period_weights_for_result,
    project_onto_simplex, project_onto_standard_basis, projected_subgradient_descent, read_table,
    split_into_periods, ClusteringMethod, DataTable, Distance, Error,
    FindRepresentativePeriodsOptions, Matrix, ProfilesTableLayout, SeedingInit, SubgradientParams,
    WeightFittingParams, WeightMatrix, WeightType,
};

#[test]
fn projections() {
    assert!(approx_eq(&project_onto_simplex(&[1.0, 1.0]), &[0.5, 0.5]));
    assert_eq!(project_onto_simplex(&[3.0]), vec![1.0]);
    assert!(approx_eq(&project_onto_simplex(&[-2.0, 1.0]), &[0.0, 1.0]));
    assert_eq!(project_onto_standard_basis(&[1.0, 10.0]), vec![0.0, 1.0]);
    assert_eq!(project_onto_standard_basis(&[10.0, 1.0]), vec![1.0, 0.0]);
    assert_eq!(project_onto_standard_basis(&[-2.0, 1.0]), vec![0.0, 1.0]);
}

#[test]
fn subgradient_descent() {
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
    assert!(approx_eq(&x, &[1.0, 0.0]));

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
    assert!(approx_eq(&x, &[0.5]));
}

/// The upstream tests use the full EU profiles (8760 h, period 168, 10 RPs);
/// we use the committed EU subset (252 h, period 24, 5 RPs) to keep the
/// repository small.
fn eu_subset() -> DataTable {
    let connection = Connection::open_in_memory().unwrap();
    let path = inputs_dir()
        .join("reference")
        .join("inputs")
        .join("eu_subset.csv");
    let path = path.to_string_lossy().replace('\\', "/");
    let mut df = read_table(&connection, &format!("read_csv('{path}')"))
        .unwrap()
        .0;
    split_into_periods(&mut df, Some(24), &ProfilesTableLayout::default()).unwrap();
    df
}

fn fitted(
    method: ClusteringMethod,
    distance: Distance,
    kmcen: bool,
    weight_type: WeightType,
) -> WeightMatrix {
    let mut opts = FindRepresentativePeriodsOptions {
        method,
        distance,
        ..Default::default()
    };
    if kmcen {
        opts.params.init = Some(SeedingInit::Kmcen);
    }
    let mut result = find_representative_periods(&eu_subset(), 5, &opts).unwrap();
    fit_rep_period_weights_for_result(
        &mut result,
        weight_type,
        1e-2,
        &WeightFittingParams {
            niters: Some(5),
            ..Default::default()
        },
    )
    .unwrap();
    result.weight_matrix
}

fn complete_row_sums(w: &WeightMatrix) -> Vec<f64> {
    (0..w.nrows() - 1).map(|i| w.row_sum(i)).collect()
}

#[test]
fn weight_fitting_dirac_and_convex() {
    let w = fitted(
        ClusteringMethod::KMeans,
        Distance::SqEuclidean,
        true,
        WeightType::Dirac,
    );
    assert!(complete_row_sums(&w).iter().all(|s| *s == 1.0));

    let w = fitted(
        ClusteringMethod::ConvexHull,
        Distance::SqEuclidean,
        false,
        WeightType::Convex,
    );
    let total: f64 = (0..w.nrows()).map(|i| w.row_sum(i)).sum();
    assert!((total - 11.0).abs() < 1e-8, "total = {total}");
    assert!(complete_row_sums(&w).iter().all(|s| (s - 1.0).abs() < 1e-8));
}

#[test]
fn weight_fitting_conical_bounded_and_conical() {
    for (method, kmcen) in [
        (ClusteringMethod::ConvexHullWithNull, false),
        (ClusteringMethod::KMeans, true),
    ] {
        let w = fitted(
            method,
            Distance::SqEuclidean,
            kmcen,
            WeightType::ConicalBounded,
        );
        assert!(complete_row_sums(&w)
            .iter()
            .all(|s| *s < 1.0 || (s - 1.0).abs() < 1e-8));
    }
    let w = fitted(
        ClusteringMethod::ConicalHull,
        Distance::CosineDist,
        true,
        WeightType::Conical,
    );
    assert!(complete_row_sums(&w).iter().all(|s| *s >= 0.0));
}

#[test]
fn bad_weight_type() {
    assert!(matches!(
        "bad".parse::<WeightType>(),
        Err(Error::Argument(m)) if m == "Unsupported weight type."
    ));
}

#[test]
fn zeroed_weights_do_not_become_nan() {
    for weight_type in [WeightType::Convex, WeightType::ConicalBounded] {
        let mut weights = WeightMatrix::dense(&Matrix::from_rows(&[vec![0.5, 0.5]]));
        fit_rep_period_weights(
            &mut weights,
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
        assert!(!weights.to_dense().as_slice().iter().any(|w| w.is_nan()));
    }
}
