//! Ports of the upstream `test/test-data-validation.jl`, `test/test-profiles-table-layout.jl`,
//! `test/test-io.jl` and `test/test-weight-fitting.jl` (TulipaClustering.jl 0.5.3).

mod common;

use std::path::{Path, PathBuf};

use common::*;
use duckdb::Connection;
use tulipa_clustering::validation::validate_required_tables_and_columns;
use tulipa_clustering::{
    find_representative_periods, fit_rep_period_weights, fit_rep_period_weights_for_result,
    project_onto_simplex, project_onto_standard_basis, projected_subgradient_descent, read_table,
    split_into_periods, validate_data, validate_layout, write_clustering_result_to_tables,
    ClusteringMethod, ClusteringResult, DataTable, Distance, Error,
    FindRepresentativePeriodsOptions, Matrix, ProfilesTableLayout, SeedingInit, SubgradientParams,
    ValidationOptions, WeightFittingParams, WeightMatrix, WeightType,
};

fn inputs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

// ---------------------------------------------------------------- validation

fn validation_options<'a>(
    schema: &'a str,
    layout: &'a ProfilesTableLayout,
    initial_representatives: &'a DataTable,
    fail_fast: bool,
) -> ValidationOptions<'a> {
    ValidationOptions {
        input_database_schema: schema,
        profiles_table_name: "profiles",
        layout,
        initial_representatives,
        fail_fast,
    }
}

#[test]
fn data_validation_exception_print() {
    let e = Error::DataValidation(vec!["example".to_string()]);
    assert_eq!(
        e.to_string(),
        "DataValidationException: The following issues were found in the data:\n- example"
    );
}

#[test]
fn validation_of_tables_and_columns() {
    let layout = ProfilesTableLayout::default();
    let empty = DataTable::new();
    for schema in ["", "input"] {
        let prefix = if schema.is_empty() {
            String::new()
        } else {
            format!("{schema}.")
        };
        let fresh = || new_connection(1982, &["name001", "name002"], 24, schema, &layout);

        let connection = fresh();
        validate_data(
            &connection,
            &validation_options(schema, &layout, &empty, false),
        )
        .unwrap();

        let connection = fresh();
        connection
            .execute_batch(&format!("ALTER TABLE {prefix}profiles RENAME TO bad_name"))
            .unwrap();
        assert!(matches!(
            validate_data(
                &connection,
                &validation_options(schema, &layout, &empty, false)
            ),
            Err(Error::DataValidation(_))
        ));
        assert_eq!(
            validate_required_tables_and_columns(&connection, schema, "profiles", &layout, &empty)
                .unwrap(),
            vec![format!(
                "Table 'profiles' expected but not found in schema '{schema}'"
            )]
        );

        for column in ["profile_name", "timestep", "value"] {
            let connection = fresh();
            connection
                .execute_batch(&format!(
                    "ALTER TABLE {prefix}profiles RENAME {column} TO badname"
                ))
                .unwrap();
            assert!(validate_data(
                &connection,
                &validation_options(schema, &layout, &empty, false)
            )
            .is_err());
            assert_eq!(
                validate_required_tables_and_columns(
                    &connection,
                    schema,
                    "profiles",
                    &layout,
                    &empty
                )
                .unwrap(),
                vec![format!(
                    "Column '{column}' is missing from table 'profiles' in schema '{schema}'"
                )]
            );
        }

        let connection = fresh();
        for column in ["year", "profile_name", "timestep", "value", "period"] {
            let mut reps = table(vec![
                ("profile_name", strs(&["a", "b"])),
                ("timestep", ints(&[1, 2])),
                ("value", floats(&[0.5, 0.6])),
                ("period", ints(&[1, 1])),
                ("year", ints(&[2020, 2020])),
            ]);
            reps.remove_column(column);
            assert!(validate_data(
                &connection,
                &validation_options(schema, &layout, &reps, false)
            )
            .is_err());
            assert_eq!(
                validate_required_tables_and_columns(
                    &connection,
                    schema,
                    "profiles",
                    &layout,
                    &reps
                )
                .unwrap(),
                vec![format!(
                    "Column '{column}' is missing from the initial representatives DataFrame. Hint! It must have the same columns as the 'profiles' table plus the 'period' column."
                )]
            );
        }

        let connection = fresh();
        connection
            .execute_batch(&format!(
                "ALTER TABLE {prefix}profiles RENAME profile_name TO badname"
            ))
            .unwrap();
        let err = validate_data(
            &connection,
            &validation_options(schema, &layout, &empty, true),
        )
        .unwrap_err();
        assert_eq!(err.error_messages().len(), 1);
    }
}

#[test]
fn layout_validation() {
    assert!(validate_layout(&ProfilesTableLayout::default()).is_empty());
    let custom = ProfilesTableLayout::builder()
        .profile_name("prof_name")
        .timestep("time_step")
        .value("val")
        .period("per")
        .year("yr")
        .scenario("scen")
        .cols_to_groupby(["yr", "scen"])
        .cols_to_crossby(Vec::<String>::new())
        .build();
    assert!(validate_layout(&custom).is_empty());

    let connection = default_connection();
    let empty = DataTable::new();
    let cases: Vec<(ProfilesTableLayout, Vec<&str>)> = vec![
        (
            ProfilesTableLayout::builder()
                .cols_to_groupby(["year", "invalid_col"])
                .build(),
            vec!["Column 'invalid_col' in 'cols_to_groupby' is not defined in the layout"],
        ),
        (
            ProfilesTableLayout::builder()
                .cols_to_crossby(["invalid_col"])
                .build(),
            vec!["Column 'invalid_col' in 'cols_to_crossby' is not defined in the layout"],
        ),
        (
            ProfilesTableLayout::builder()
                .cols_to_groupby(["year"])
                .cols_to_crossby(["year", "scenario"])
                .build(),
            vec!["Columns [:year] are present in both 'cols_to_groupby' and 'cols_to_crossby'. These should be disjoint."],
        ),
        (
            ProfilesTableLayout::builder()
                .cols_to_groupby(["year", "scenario"])
                .cols_to_crossby(["year", "scenario"])
                .build(),
            vec!["Columns [:year, :scenario] are present in both 'cols_to_groupby' and 'cols_to_crossby'. These should be disjoint."],
        ),
    ];
    for (layout, expected) in cases {
        assert!(matches!(
            validate_data(&connection, &validation_options("", &layout, &empty, false)),
            Err(Error::DataValidation(_))
        ));
        assert_eq!(validate_layout(&layout), expected);
    }

    let layout = ProfilesTableLayout::builder()
        .cols_to_groupby(["year", "invalid_col1"])
        .cols_to_crossby(["invalid_col2"])
        .build();
    let err =
        validate_data(&connection, &validation_options("", &layout, &empty, true)).unwrap_err();
    assert_eq!(err.error_messages().len(), 2);
}

// -------------------------------------------------------------------- layout

#[test]
fn layout_defaults_and_overrides() {
    let layout = ProfilesTableLayout::default();
    assert_eq!(layout.value, "value");
    assert_eq!(layout.timestep, "timestep");
    assert_eq!(layout.period, "period");
    assert_eq!(layout.profile_name, "profile_name");
    assert_eq!(layout.year, "year");
    assert_eq!(layout.scenario, "scenario");
    assert_eq!(layout.cols_to_groupby, vec!["year"]);
    assert!(layout.cols_to_crossby.is_empty());

    let layout = ProfilesTableLayout::builder()
        .value("val")
        .timestep("ts")
        .period("per")
        .profile_name("name")
        .year("yr")
        .scenario("scen")
        .cols_to_groupby(["year", "scenario"])
        .build();
    assert_eq!(
        (
            layout.value.as_str(),
            layout.timestep.as_str(),
            layout.period.as_str(),
            layout.profile_name.as_str(),
            layout.year.as_str(),
            layout.scenario.as_str()
        ),
        ("val", "ts", "per", "name", "yr", "scen")
    );
    assert_eq!(layout.cols_to_groupby, vec!["year", "scenario"]);
}

#[test]
fn layout_from_file() {
    let path = inputs_dir()
        .join("inputs")
        .join("dataframe-layout-example.toml");
    let layout = ProfilesTableLayout::from_file(&path).unwrap();
    assert_eq!(layout.value, "energy");
    assert_eq!(layout.timestep, "time_index");
    assert_eq!(layout.period, "scenario_period");

    let layout = ProfilesTableLayout::builder_from_file(&path)
        .unwrap()
        .value("override_value")
        .build();
    assert_eq!(layout.value, "override_value");
    assert_eq!(layout.timestep, "time_index");
    assert_eq!(layout.period, "scenario_period");

    assert!(matches!(
        ProfilesTableLayout::from_file(""),
        Err(Error::Argument(_))
    ));
    assert!(matches!(
        ProfilesTableLayout::from_file("nonexistent.toml"),
        Err(Error::Argument(_))
    ));
}

// ------------------------------------------------------------------------ io

fn table_names(connection: &Connection, schema: &str) -> Vec<String> {
    let mut stmt = connection
        .prepare("SELECT table_name FROM duckdb_tables() WHERE schema_name = ? ORDER BY table_name")
        .unwrap();
    stmt.query_map([schema], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Deterministic pseudo-random values in [0, 1) replacing Julia's `rand`.
fn pseudo_random(n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| ((i as f64 * 0.618_033_988_75 + 0.1).fract() * 7.0).fract())
        .collect()
}

const OUTPUT_TABLES: [&str; 4] = [
    "profiles_rep_periods",
    "rep_periods_data",
    "rep_periods_mapping",
    "timeframe_data",
];

#[test]
fn output_saving_with_single_clustering_result() {
    let (timeframe_duration, num_rep_periods, period_duration) = (20usize, 3usize, 6i64);
    for schema in ["", "cluster"] {
        let mut profiles = table(vec![
            (
                "profile_name",
                strs(&repeat(&["solar", "wind"], timeframe_duration, 1)),
            ),
            (
                "timestep",
                ints(&repeat(&range(1, timeframe_duration as i64), 1, 2)),
            ),
            ("value", floats(&pseudo_random(2 * timeframe_duration))),
        ]);
        let layout = ProfilesTableLayout::default();
        split_into_periods(&mut profiles, Some(period_duration), &layout).unwrap();
        let result =
            find_representative_periods(&profiles, num_rep_periods, &Default::default()).unwrap();

        let connection = Connection::open_in_memory().unwrap();
        write_clustering_result_to_tables(&connection, &result, schema).unwrap();
        let (schema_name, prefix) = if schema.is_empty() {
            ("main".to_string(), String::new())
        } else {
            (schema.to_string(), format!("{schema}."))
        };
        assert_eq!(table_names(&connection, &schema_name), OUTPUT_TABLES);

        let rp_data = read_table(&connection, &format!("{prefix}rep_periods_data"))
            .unwrap()
            .0;
        assert_eq!(int_column(&rp_data, "rep_period"), vec![1, 2, 3]);
        assert_eq!(int_column(&rp_data, "num_timesteps"), vec![6, 6, 2]);
        assert!(float_column(&rp_data, "resolution")
            .iter()
            .all(|r| *r == 1.0));

        let rebuilt = ClusteringResult::new(result.profiles.clone(), result.weight_matrix.clone());
        assert_eq!(rebuilt.profiles, result.profiles);
        assert_eq!(rebuilt.weight_matrix, result.weight_matrix);
    }
}

#[test]
fn output_saving_with_custom_layout() {
    let (timeframe_duration, num_rep_periods, period_duration) = (24usize, 2usize, 12i64);
    let n = 2 * timeframe_duration;
    let mut profiles = table(vec![
        (
            "profile_name",
            strs(&repeat(&["wind", "solar"], timeframe_duration, 1)),
        ),
        (
            "ts",
            ints(&repeat(&range(1, timeframe_duration as i64), 1, 2)),
        ),
        ("val", floats(&pseudo_random(n))),
        ("years", ints(&vec![2030; n])),
        ("scn", ints(&vec![1; n])),
    ]);
    let layout = ProfilesTableLayout::builder()
        .timestep("ts")
        .value("val")
        .year("years")
        .scenario("scn")
        .build();
    split_into_periods(&mut profiles, Some(period_duration), &layout).unwrap();
    let opts = FindRepresentativePeriodsOptions {
        layout,
        ..Default::default()
    };
    let result = find_representative_periods(&profiles, num_rep_periods, &opts).unwrap();
    let connection = Connection::open_in_memory().unwrap();
    write_clustering_result_to_tables(&connection, &result, "").unwrap();
    assert_eq!(table_names(&connection, "main"), OUTPUT_TABLES);

    let sorted_names = |t: &DataTable| {
        let mut n = t.names().to_vec();
        n.sort();
        n
    };
    let profiles_rp = read_table(&connection, "profiles_rep_periods").unwrap().0;
    assert_eq!(
        sorted_names(&profiles_rp),
        vec!["profile_name", "rep_period", "scn", "ts", "val", "years"]
    );
    assert_eq!(profiles_rp.nrows(), 2 * 12 * num_rep_periods);
    let mapping = read_table(&connection, "rep_periods_mapping").unwrap().0;
    assert_eq!(
        sorted_names(&mapping),
        vec!["period", "rep_period", "weight"]
    );
    assert!(float_column(&mapping, "weight").iter().all(|w| *w >= 0.0));
    let rp_data = read_table(&connection, "rep_periods_data").unwrap().0;
    assert_eq!(
        sorted_names(&rp_data),
        vec!["num_timesteps", "rep_period", "resolution"]
    );
    assert_eq!(int_column(&rp_data, "rep_period"), vec![1, 2]);
    let timeframe = read_table(&connection, "timeframe_data").unwrap().0;
    assert_eq!(sorted_names(&timeframe), vec!["num_timesteps", "period"]);
    assert_eq!(timeframe.nrows(), result.weight_matrix.nrows());
}

#[test]
fn dropped_incomplete_periods_keep_complete_output_durations() {
    let profiles = table(vec![
        ("period", ints(&[1, 1, 2, 2, 3])),
        ("timestep", ints(&[1, 2, 1, 2, 1])),
        ("profile_name", strs(&["wind"; 5])),
        ("value", ints(&range(1, 5))),
    ]);
    let opts = FindRepresentativePeriodsOptions {
        drop_incomplete_last_period: true,
        method: ClusteringMethod::KMedoids,
        ..Default::default()
    };
    let result = find_representative_periods(&profiles, 2, &opts).unwrap();
    let connection = Connection::open_in_memory().unwrap();
    write_clustering_result_to_tables(&connection, &result, "").unwrap();
    let rp_data = read_table(&connection, "(FROM rep_periods_data ORDER BY rep_period)")
        .unwrap()
        .0;
    let timeframe = read_table(&connection, "(FROM timeframe_data ORDER BY period)")
        .unwrap()
        .0;
    assert_eq!(int_column(&rp_data, "num_timesteps"), vec![2, 2]);
    assert_eq!(int_column(&timeframe, "num_timesteps"), vec![2, 2]);
}

// ------------------------------------------------------------ weight fitting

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
