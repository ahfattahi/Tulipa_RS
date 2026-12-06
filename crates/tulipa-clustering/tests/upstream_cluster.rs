//! Port of the upstream `test/test-cluster.jl` (TulipaClustering.jl 0.5.3).

mod common;

use common::*;
use tulipa_clustering::{
    combine_periods, find_auxiliary_data, find_representative_periods, greedy_convex_hull,
    split_into_periods, validate_df_and_find_key_columns, validate_initial_representatives,
    ClusteringMethod, ClusteringParams, ClusteringResult, DataTable, Distance, Error,
    FindRepresentativePeriodsOptions, Matrix, ProfilesTableLayout, SeedingInit, SubgradientParams,
};

fn custom_layout() -> ProfilesTableLayout {
    ProfilesTableLayout::builder()
        .period("p")
        .timestep("ts")
        .value("val")
        .build()
}

/// The 2-period solar/nuclear data used throughout the upstream tests.
fn two_periods(layout: &ProfilesTableLayout) -> DataTable {
    table(vec![
        (&layout.period, ints(&repeat(&range(1, 2), 4, 1))),
        (&layout.timestep, ints(&repeat(&range(1, 2), 2, 2))),
        ("technology", strs(&repeat(&["Solar", "Nuclear"], 1, 4))),
        (&layout.value, ints(&range(5, 12))),
    ])
}

fn three_periods_odd_values() -> DataTable {
    table(vec![
        ("period", ints(&repeat(&range(1, 3), 4, 1))),
        ("timestep", ints(&repeat(&range(1, 2), 2, 3))),
        ("technology", strs(&repeat(&["Solar", "Nuclear"], 1, 6))),
        ("value", ints(&repeat(&[1, 3, 5, 7, 9, 11], 2, 1))),
    ])
}

fn one_representative() -> DataTable {
    table(vec![
        ("period", ints(&[1, 1, 1, 1])),
        ("timestep", ints(&[1, 1, 2, 2])),
        (
            "technology",
            strs(&["Nuclear", "Solar", "Nuclear", "Solar"]),
        ),
        ("value", ints(&[11, 11, 13, 13])),
    ])
}

fn two_representatives() -> DataTable {
    table(vec![
        ("period", ints(&repeat(&range(1, 2), 4, 1))),
        ("timestep", ints(&repeat(&range(1, 2), 2, 2))),
        ("technology", strs(&repeat(&["Nuclear", "Solar"], 1, 4))),
        ("value", ints(&[2, 1, 4, 3, 14, 13, 16, 15])),
    ])
}

fn first_rep_1_to_4() -> DataTable {
    table(vec![
        ("period", ints(&[1, 1, 1, 1])),
        ("timestep", ints(&[1, 1, 2, 2])),
        (
            "technology",
            strs(&["Solar", "Nuclear", "Solar", "Nuclear"]),
        ),
        ("value", ints(&[1, 2, 3, 4])),
    ])
}

fn with_incomplete_period(mut df: DataTable) -> DataTable {
    let extra = table(vec![
        ("period", ints(&[3, 3])),
        ("timestep", ints(&[1, 1])),
        ("technology", strs(&["Solar", "Nuclear"])),
        ("value", ints(&[6, 6])),
    ]);
    df.append(&extra).unwrap();
    df
}

fn options(method: ClusteringMethod) -> FindRepresentativePeriodsOptions {
    FindRepresentativePeriodsOptions {
        method,
        ..Default::default()
    }
}

fn kmcen(method: ClusteringMethod) -> FindRepresentativePeriodsOptions {
    let mut o = options(method);
    o.params.init = Some(SeedingInit::Kmcen);
    o
}

fn with_reps(
    method: ClusteringMethod,
    reps: DataTable,
    heuristic_distance: bool,
) -> FindRepresentativePeriodsOptions {
    FindRepresentativePeriodsOptions {
        method,
        initial_representatives: reps,
        params: ClusteringParams {
            heuristic_distance,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn dense_weights(result: &ClusteringResult) -> Vec<Vec<f64>> {
    let w = &result.weight_matrix;
    (0..w.nrows())
        .map(|i| (0..w.ncols()).map(|j| w.get(i, j)).collect())
        .collect()
}

fn rp_values(result: &ClusteringResult, rp: i64, value_col: &str) -> Vec<f64> {
    let rps = int_column(&result.profiles, "rep_period");
    float_column(&result.profiles, value_col)
        .into_iter()
        .zip(rps)
        .filter(|(_, r)| *r == rp)
        .map(|(v, _)| v)
        .collect()
}

fn is_domain(e: &Error) -> bool {
    matches!(e, Error::Domain(_))
}

fn is_argument(e: &Error) -> bool {
    matches!(e, Error::Argument(_))
}

#[test]
fn combine_periods_returns_correct_table() {
    let mut df = table(vec![
        ("period", ints(&[1, 1, 2])),
        ("timestep", ints(&[1, 2, 1])),
        ("value", ints(&[1, 2, 3])),
    ]);
    combine_periods(&mut df, &ProfilesTableLayout::default()).unwrap();
    assert_eq!((df.nrows(), df.ncols()), (3, 2));
    assert_eq!(int_column(&df, "timestep"), vec![1, 2, 3]);
    assert_eq!(int_column(&df, "value"), vec![1, 2, 3]);

    let layout = ProfilesTableLayout::builder()
        .timestep("ts")
        .period("p")
        .build();
    let mut df = table(vec![
        ("p", ints(&[1, 1, 2])),
        ("ts", ints(&[1, 2, 1])),
        ("value", ints(&[1, 2, 3])),
    ]);
    combine_periods(&mut df, &layout).unwrap();
    assert_eq!((df.nrows(), df.ncols()), (3, 2));
    assert_eq!(int_column(&df, "ts"), vec![1, 2, 3]);
}

#[test]
fn combine_periods_errors_and_noop() {
    let mut df = table(vec![
        ("period", ints(&[1, 1, 2])),
        ("value", ints(&[1, 2, 3])),
    ]);
    assert!(is_domain(
        &combine_periods(&mut df, &ProfilesTableLayout::default()).unwrap_err()
    ));

    let mut df = table(vec![("timestep", ints(&[1, 2])), ("value", ints(&[1, 2]))]);
    combine_periods(&mut df, &ProfilesTableLayout::default()).unwrap();
    assert_eq!((df.nrows(), df.ncols()), (2, 2));
    assert_eq!(int_column(&df, "timestep"), vec![1, 2]);
}

#[test]
fn auxiliary_data_default_and_custom_layout() {
    for layout in [ProfilesTableLayout::default(), custom_layout()] {
        let df = table(vec![
            (&layout.period, ints(&[1, 1, 2, 2, 3])),
            (&layout.timestep, ints(&[1, 2, 1, 2, 1])),
            ("a", strs(&["x"; 5])),
            (&layout.value, ints(&range(10, 14))),
        ]);
        let aux = find_auxiliary_data(&df, &layout).unwrap();
        assert_eq!(aux.key_columns, vec![layout.timestep.clone(), "a".into()]);
        assert_eq!(aux.period_duration, 2);
        assert_eq!(aux.last_period_duration, 1);
        assert_eq!(aux.n_periods, 3);
    }
}

#[test]
fn missing_columns_errors_respect_layout() {
    let layout = custom_layout();
    let bad = [
        table(vec![("val", ints(&[1]))]),
        table(vec![("p", ints(&[1])), ("ts", ints(&[1]))]),
        table(vec![("ts", ints(&[1])), ("val", ints(&[1]))]),
    ];
    for df in &bad {
        assert!(is_domain(&find_auxiliary_data(df, &layout).unwrap_err()));
        assert!(is_domain(
            &validate_df_and_find_key_columns(df, &layout).unwrap_err()
        ));
    }
    let default = ProfilesTableLayout::default();
    for df in [
        table(vec![("value", ints(&[1]))]),
        table(vec![("a", ints(&[1]))]),
        table(vec![("timestep", ints(&[1])), ("value", ints(&[1]))]),
    ] {
        assert!(is_domain(
            &validate_df_and_find_key_columns(&df, &default).unwrap_err()
        ));
    }
}

#[test]
fn key_columns_are_found() {
    let df = table(vec![
        ("period", ints(&[1, 1, 2])),
        ("timestep", ints(&[1, 2, 1])),
        ("a", strs(&["a"; 3])),
        ("value", ints(&[1, 2, 3])),
    ]);
    assert_eq!(
        validate_df_and_find_key_columns(&df, &ProfilesTableLayout::default()).unwrap(),
        vec!["timestep", "a"]
    );
    let df = table(vec![
        ("p", ints(&[1, 1, 2])),
        ("ts", ints(&[1, 2, 1])),
        ("a", strs(&["a"; 3])),
        ("val", ints(&[1, 2, 3])),
    ]);
    assert_eq!(
        validate_df_and_find_key_columns(&df, &custom_layout()).unwrap(),
        vec!["ts", "a"]
    );
}

#[test]
fn custom_layout_initial_representatives_do_not_mutate_inputs() {
    let layout = custom_layout();
    let clustering_data = two_periods(&layout);
    let representatives = table(vec![
        ("p", ints(&[1, 1, 1, 1])),
        ("ts", ints(&[1, 1, 2, 2])),
        (
            "technology",
            strs(&["Solar", "Nuclear", "Solar", "Nuclear"]),
        ),
        ("val", ints(&[1, 2, 3, 4])),
    ]);
    let before = (clustering_data.clone(), representatives.clone());
    let mut opts = with_reps(ClusteringMethod::KMedoids, representatives.clone(), true);
    opts.layout = layout.clone();
    let result = find_representative_periods(&clustering_data, 2, &opts).unwrap();
    opts.method = ClusteringMethod::ConvexHull;
    let hull_result = find_representative_periods(&clustering_data, 2, &opts).unwrap();
    assert_eq!((clustering_data, representatives), before);
    assert_eq!(rp_values(&result, 2, "val"), vec![1.0, 2.0, 3.0, 4.0]);
    assert_eq!(rp_values(&hull_result, 1, "val"), vec![1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn period_splitting() {
    let mut df = table(vec![
        ("timestep", ints(&[1, 2, 3])),
        ("value", ints(&[1, 2, 3])),
    ]);
    split_into_periods(&mut df, Some(2), &ProfilesTableLayout::default()).unwrap();
    assert_eq!((df.nrows(), df.ncols()), (3, 3));
    assert_eq!(int_column(&df, "period"), vec![1, 1, 2]);
    assert_eq!(int_column(&df, "timestep"), vec![1, 2, 1]);
    assert_eq!(int_column(&df, "value"), vec![1, 2, 3]);

    let layout = ProfilesTableLayout::builder()
        .timestep("ts")
        .period("p")
        .build();
    let mut df = table(vec![("ts", ints(&[1, 2, 3])), ("value", ints(&[1, 2, 3]))]);
    split_into_periods(&mut df, Some(2), &layout).unwrap();
    assert_eq!(int_column(&df, "p"), vec![1, 1, 2]);
    assert_eq!(int_column(&df, "ts"), vec![1, 2, 1]);

    let mut df = table(vec![
        ("timestep", ints(&[1, 2, 3])),
        ("value", ints(&[1, 2, 3])),
    ]);
    split_into_periods(&mut df, None, &ProfilesTableLayout::default()).unwrap();
    assert_eq!(int_column(&df, "period"), vec![1, 1, 1]);
    assert_eq!(int_column(&df, "timestep"), vec![1, 2, 3]);

    let layout = ProfilesTableLayout::builder()
        .timestep("time_step")
        .period("periods")
        .build();
    let mut df = table(vec![
        ("time_step", ints(&[1, 2, 3])),
        ("value", ints(&[1, 2, 3])),
    ]);
    split_into_periods(&mut df, None, &layout).unwrap();
    assert_eq!(int_column(&df, "periods"), vec![1, 1, 1]);
    assert_eq!(int_column(&df, "time_step"), vec![1, 2, 3]);

    let mut df = table(vec![
        ("timestep", ints(&repeat(&range(1, 4), 2, 1))),
        ("profile_name", strs(&repeat(&["Solar", "Nuclear"], 1, 4))),
        ("value", ints(&range(5, 12))),
    ]);
    split_into_periods(&mut df, Some(2), &ProfilesTableLayout::default()).unwrap();
    assert_eq!((df.nrows(), df.ncols()), (8, 4));
}

#[test]
fn partitional_methods_return_original_periods_when_n_rp_equals_n_periods() {
    let default = ProfilesTableLayout::default();
    for method in [ClusteringMethod::KMeans, ClusteringMethod::KMedoids] {
        let data = two_periods(&default);
        let result = find_representative_periods(&data, 2, &kmcen(method)).unwrap();
        assert_eq!(dense_weights(&result), vec![vec![1.0, 0.0], vec![0.0, 1.0]]);

        let truncated = data.take_rows(&(0..6).collect::<Vec<_>>());
        let result = find_representative_periods(&truncated, 2, &kmcen(method)).unwrap();
        assert_eq!(dense_weights(&result), vec![vec![1.0, 0.0], vec![0.0, 1.0]]);

        let data3 = table(vec![
            ("period", ints(&repeat(&range(1, 3), 4, 1))),
            ("timestep", ints(&repeat(&range(1, 2), 2, 3))),
            ("technology", strs(&repeat(&["Solar", "Nuclear"], 1, 6))),
            ("value", ints(&range(5, 16))),
        ])
        .take_rows(&(0..10).collect::<Vec<_>>());
        let mut opts = kmcen(method);
        opts.drop_incomplete_last_period = true;
        let result = find_representative_periods(&data3, 2, &opts).unwrap();
        assert_eq!(
            dense_weights(&result),
            vec![vec![1.25, 0.0], vec![0.0, 1.25]]
        );

        let layout = custom_layout();
        let mut opts = kmcen(method);
        opts.layout = layout.clone();
        let result = find_representative_periods(&two_periods(&layout), 2, &opts).unwrap();
        assert_eq!(dense_weights(&result), vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
    }
}

#[test]
fn convex_hull_finds_the_hull() {
    let data = two_periods(&ProfilesTableLayout::default());
    for heuristic_distance in [true, false] {
        let opts = with_reps(
            ClusteringMethod::ConvexHull,
            DataTable::new(),
            heuristic_distance,
        );
        let result = find_representative_periods(&data, 2, &opts).unwrap();
        assert_eq!(dense_weights(&result), vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
    }
    let layout = custom_layout();
    let mut opts = options(ClusteringMethod::ConvexHull);
    opts.layout = layout.clone();
    let result = find_representative_periods(&two_periods(&layout), 2, &opts).unwrap();
    assert_eq!(dense_weights(&result), vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
}

#[test]
fn convex_hull_with_null_picks_furthest_point_from_zero() {
    let data = table(vec![
        ("period", ints(&[1, 2])),
        ("value", floats(&[1.0, 0.5])),
        ("timestep", ints(&[1, 1])),
    ]);
    let result =
        find_representative_periods(&data, 1, &options(ClusteringMethod::ConvexHullWithNull))
            .unwrap();
    assert_eq!(float_column(&result.profiles, "value"), vec![1.0]);

    let layout = custom_layout();
    let data = table(vec![
        ("p", ints(&[1, 2])),
        ("val", floats(&[1.0, 0.5])),
        ("ts", ints(&[1, 1])),
    ]);
    let mut opts = options(ClusteringMethod::ConvexHullWithNull);
    opts.layout = layout;
    let result = find_representative_periods(&data, 1, &opts).unwrap();
    assert_eq!(float_column(&result.profiles, "val"), vec![1.0]);
}

#[test]
fn bad_method_and_distance() {
    assert!(is_argument(
        &"bad_method".parse::<ClusteringMethod>().unwrap_err()
    ));
    let data = two_periods(&ProfilesTableLayout::default());
    let mut opts = options(ClusteringMethod::ConvexHullWithNull);
    opts.distance = Distance::CosineDist;
    assert!(is_argument(
        &find_representative_periods(&data, 2, &opts).unwrap_err()
    ));
}

#[test]
fn bad_number_of_representative_periods() {
    let data = two_periods(&ProfilesTableLayout::default());
    for n in [0, 3] {
        assert!(is_argument(
            &find_representative_periods(&data, n, &Default::default()).unwrap_err()
        ));
    }
    let mut data = data;
    data.append(&table(vec![
        ("period", ints(&[3, 3])),
        ("timestep", ints(&[1, 1])),
        ("technology", strs(&["Solar", "Nuclear"])),
        ("value", ints(&[13, 14])),
    ]))
    .unwrap();
    let opts = FindRepresentativePeriodsOptions {
        drop_incomplete_last_period: true,
        ..Default::default()
    };
    assert!(is_argument(
        &find_representative_periods(&data, 3, &opts).unwrap_err()
    ));
}

#[test]
fn greedy_convex_hull_edge_cases() {
    let identity = Matrix::from_rows(&[vec![1.0, 0.0], vec![0.0, 1.0]]);
    let params = SubgradientParams::default();
    assert!(is_argument(
        &greedy_convex_hull(
            &identity,
            10,
            Distance::Euclidean,
            Some(vec![1, 2]),
            None,
            &params,
            true
        )
        .unwrap_err()
    ));
    let hull = greedy_convex_hull(
        &identity,
        1,
        Distance::Euclidean,
        Some(vec![1, 2]),
        None,
        &params,
        true,
    )
    .unwrap();
    assert_eq!(hull.len(), 1);
}

fn validate(
    reps: &DataTable,
    data: &DataTable,
    excluded: bool,
    n_rp: usize,
    layout: &ProfilesTableLayout,
) -> Error {
    let aux = find_auxiliary_data(data, layout).unwrap();
    validate_initial_representatives(reps, data, &aux, excluded, n_rp, layout).unwrap_err()
}

#[test]
fn validating_initial_representatives() {
    for layout in [custom_layout(), ProfilesTableLayout::default()] {
        let data = two_periods(&layout);
        let no_periods = table(vec![
            (&layout.timestep, ints(&[1, 2])),
            (&layout.value, ints(&[1, 2])),
        ]);
        let e = validate(&no_periods, &data, false, 1, &layout);
        assert!(is_domain(&e));
        assert_eq!(
            e.message(),
            format!(
                "DataFrame must contain column `{}`; call split_into_periods! to split it into periods.",
                layout.period
            )
        );

        let mut other_keys = data.clone();
        other_keys.rename_column("technology", "demand").unwrap();
        let e = validate(&other_keys, &data, false, 1, &layout);
        assert!(is_argument(&e));
        assert_eq!(
            e.message(),
            format!(
                "Key columns of initial represenatives do not match clustering data\nExpected was: [:{ts}, :technology] \nFound was: [:{ts}, :demand]",
                ts = layout.timestep
            )
        );
    }

    let default = ProfilesTableLayout::default();
    let data = table(vec![
        ("period", ints(&repeat(&range(1, 2), 6, 1))),
        ("timestep", ints(&repeat(&range(1, 3), 2, 2))),
        ("technology", strs(&repeat(&["Solar", "Nuclear"], 1, 6))),
        ("value", ints(&range(5, 16))),
    ]);
    let incomplete = table(vec![
        ("period", ints(&[1, 1, 1, 1])),
        ("timestep", ints(&[1, 1, 2, 2])),
        ("technology", strs(&repeat(&["Solar", "Nuclear"], 1, 2))),
        ("value", ints(&range(5, 8))),
    ]);
    assert_eq!(
        validate(&incomplete, &data, false, 1, &default).message(),
        "Initial representatives have an incomplete last period, which is not allowed"
    );

    let solar_only = table(vec![
        ("period", ints(&repeat(&range(1, 2), 3, 1))),
        ("timestep", ints(&repeat(&range(1, 3), 1, 2))),
        ("technology", strs(&["Solar"; 6])),
        ("value", ints(&range(5, 10))),
    ]);
    assert_eq!(
        validate(&solar_only, &data, false, 1, &default).message(),
        "Initial representatives and clustering data do not have the same keys\nThere are 0 extra keys in initial representatives\nand 6 extra keys in clustering data."
    );

    let data = two_periods(&default);
    assert_eq!(
        validate(&data, &data, false, 1, &default).message(),
        "The number of representative periods is 1 but has to be at least 2."
    );
    let extended = with_incomplete_period(data.clone());
    assert_eq!(
        validate(&data, &extended, true, 2, &default).message(),
        "The number of representative periods is 2 but has to be at least 3."
    );
}

#[test]
fn partitional_methods_with_initial_representatives() {
    let default = ProfilesTableLayout::default();
    for method in [ClusteringMethod::KMeans, ClusteringMethod::KMedoids] {
        let opts = with_reps(method, first_rep_1_to_4(), true);
        let result = find_representative_periods(&two_periods(&default), 2, &opts).unwrap();
        assert_eq!(rp_values(&result, 2, "value"), vec![1.0, 2.0, 3.0, 4.0]);

        let data = with_incomplete_period(two_periods(&default));
        let result = find_representative_periods(&data, 3, &opts).unwrap();
        assert_eq!(rp_values(&result, 2, "value"), vec![1.0, 2.0, 3.0, 4.0]);
        assert_eq!(rp_values(&result, 3, "value"), vec![6.0, 6.0]);
    }

    let reps = table(vec![
        ("period", ints(&[1, 1, 1, 1])),
        ("timestep", ints(&[1, 1, 2, 2])),
        (
            "technology",
            strs(&["Nuclear", "Solar", "Nuclear", "Solar"]),
        ),
        ("value", ints(&[2, 1, 4, 3])),
    ]);
    let opts = with_reps(ClusteringMethod::KMedoids, reps, true);
    let result = find_representative_periods(&two_periods(&default), 2, &opts).unwrap();
    assert_eq!(result.rp_matrix.unwrap().col(1), &[1.0, 2.0, 3.0, 4.0]);

    let opts = with_reps(ClusteringMethod::KMedoids, first_rep_1_to_4(), true);
    let result = find_representative_periods(&two_periods(&default), 1, &opts).unwrap();
    assert_eq!(rp_values(&result, 1, "value"), vec![1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn hulls_with_initial_representatives_already_all_representatives() {
    let data = two_periods(&ProfilesTableLayout::default());
    for method in [
        ClusteringMethod::ConvexHull,
        ClusteringMethod::ConvexHullWithNull,
        ClusteringMethod::ConicalHull,
    ] {
        let opts = with_reps(method, two_representatives(), true);
        let result = find_representative_periods(&data, 2, &opts).unwrap();
        assert_eq!(rp_values(&result, 1, "value"), vec![2.0, 1.0, 4.0, 3.0]);
        assert_eq!(rp_values(&result, 2, "value"), vec![14.0, 13.0, 16.0, 15.0]);
    }
}

#[test]
fn hulls_with_one_initial_representative() {
    let data = three_periods_odd_values();
    for heuristic_distance in [true, false] {
        let opts = with_reps(
            ClusteringMethod::ConvexHull,
            one_representative(),
            heuristic_distance,
        );
        let result = find_representative_periods(&data, 2, &opts).unwrap();
        assert_eq!(rp_values(&result, 1, "value"), vec![11.0, 11.0, 13.0, 13.0]);
        assert_eq!(rp_values(&result, 2, "value"), vec![1.0, 1.0, 3.0, 3.0]);
        assert_eq!(
            dense_weights(&result),
            vec![vec![0.0, 1.0], vec![0.0, 1.0], vec![1.0, 0.0]]
        );

        // The upstream "conical hull" cases also use `:convex_hull_with_null`.
        let opts = with_reps(
            ClusteringMethod::ConvexHullWithNull,
            one_representative(),
            heuristic_distance,
        );
        let result = find_representative_periods(&data, 2, &opts).unwrap();
        assert_eq!(rp_values(&result, 1, "value"), vec![11.0, 11.0, 13.0, 13.0]);
    }

    let opts = with_reps(ClusteringMethod::ConvexHull, one_representative(), true);
    let result = find_representative_periods(&data, 2, &opts).unwrap();
    let clustering_matrix = result.clustering_matrix.unwrap();
    assert!(!clustering_matrix.as_slice().contains(&13.0));
}

#[test]
fn weights_are_equal_when_representatives_need_not_be_found() {
    let data = two_periods(&ProfilesTableLayout::default());
    let mut hull = with_reps(ClusteringMethod::ConvexHull, two_representatives(), true);
    hull.distance = Distance::CosineDist;
    let mut medoids = hull.clone();
    medoids.method = ClusteringMethod::KMedoids;
    let w1 = find_representative_periods(&data, 2, &hull).unwrap();
    let w2 = find_representative_periods(&data, 2, &medoids).unwrap();
    assert_eq!(dense_weights(&w1), dense_weights(&w2));
}
