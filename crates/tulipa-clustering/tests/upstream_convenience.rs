//! Port of the upstream `test/test-convenience.jl` (TulipaClustering.jl 0.5.3).

mod common;

use common::*;
use duckdb::Connection;
use tulipa_clustering::{
    cluster, dummy_cluster, transform_wide_to_long, ClusterOptions, DataTable, Error,
    ProfilesTableLayout, WeightFittingParams, WideToLongOptions,
};

fn column_names(connection: &Connection, schema: &str, table: &str) -> Vec<String> {
    let schema = if schema.is_empty() { "main" } else { schema };
    let mut stmt = connection
        .prepare(
            "SELECT column_name FROM duckdb_columns()
             WHERE schema_name = ? AND table_name = ? ORDER BY column_name",
        )
        .unwrap();
    stmt.query_map([schema, table], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn query_i64(connection: &Connection, sql: &str) -> Vec<i64> {
    let mut stmt = connection.prepare(sql).unwrap();
    stmt.query_map([], |r| r.get::<_, i64>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn query_f64(connection: &Connection, sql: &str) -> Vec<f64> {
    let mut stmt = connection.prepare(sql).unwrap();
    stmt.query_map([], |r| r.get::<_, f64>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn query_str(connection: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = connection.prepare(sql).unwrap();
    stmt.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn count(connection: &Connection, sql: &str) -> i64 {
    query_i64(connection, &format!("SELECT COUNT(*) FROM ({sql})"))[0]
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn layout(groupby: &[&str], crossby: &[&str]) -> ProfilesTableLayout {
    ProfilesTableLayout::builder()
        .cols_to_groupby(groupby.iter().copied())
        .cols_to_crossby(crossby.iter().copied())
        .build()
}

fn options(layout: ProfilesTableLayout, niters: usize) -> ClusterOptions {
    ClusterOptions {
        layout,
        weight_fitting_params: WeightFittingParams {
            niters: Some(niters),
            ..Default::default()
        },
        ..Default::default()
    }
}

const PROFILES: [&str; 2] = ["profile_A", "profile_B"];
const YEARS: [i64; 2] = [2020, 2021];
const SCENARIOS: [i64; 2] = [1, 2];
const PERIOD_DURATION: usize = 24;
const NUM_PERIODS: usize = 3;
const NUM_RPS: usize = 2;

fn multi_connection() -> Connection {
    new_connection_multi_scenario_year(
        &PROFILES,
        PERIOD_DURATION * NUM_PERIODS,
        &YEARS,
        &SCENARIOS,
        &ProfilesTableLayout::default(),
    )
}

/// One constant-valued representative day per profile (period 1).
fn representative(year: i64, scenario: Option<i64>, profile: &str, value: f64) -> DataTable {
    let n = PERIOD_DURATION;
    let mut columns = vec![
        ("period", ints(&vec![1; n])),
        ("timestep", ints(&range(1, n as i64))),
        ("year", ints(&vec![year; n])),
    ];
    if let Some(s) = scenario {
        columns.push(("scenario", ints(&vec![s; n])));
    }
    columns.push(("profile_name", strs(&vec![profile; n])));
    columns.push(("value", floats(&vec![value; n])));
    table(columns)
}

fn concat(tables: Vec<DataTable>) -> DataTable {
    let mut iter = tables.into_iter();
    let mut out = iter.next().unwrap();
    for t in iter {
        out.append(&t).unwrap();
    }
    out
}

fn has_value(connection: &Connection, filter: &str, expected: f64) -> bool {
    let values = query_f64(
        connection,
        &format!("SELECT DISTINCT value FROM profiles_rep_periods WHERE {filter}"),
    );
    assert!(!values.is_empty(), "no rows for {filter}");
    values.iter().any(|v| (v - expected).abs() < 1e-10)
}

fn check_crossby_mapping(connection: &Connection) {
    assert_eq!(
        column_names(connection, "", "rep_periods_mapping"),
        names(&["period", "rep_period", "scenario", "weight", "year"])
    );
    assert_eq!(
        count(connection, "FROM rep_periods_mapping") as usize,
        YEARS.len() * SCENARIOS.len() * NUM_PERIODS
    );
    let max_periods = query_i64(
        connection,
        "SELECT MAX(period) FROM rep_periods_mapping GROUP BY year, scenario",
    );
    assert_eq!(
        max_periods,
        vec![NUM_PERIODS as i64; YEARS.len() * SCENARIOS.len()]
    );
}

#[test]
fn transform_wide_to_long_works() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE t_wide AS
            SELECT 2030 AS year, i AS timestep, 2.0*i AS name1, i * i AS name2, 0.0 AS name3,
            FROM generate_series(1, 24) AS s(i)",
        )
        .unwrap();
    let opts = WideToLongOptions::default();
    transform_wide_to_long(&connection, "t_wide", "t_long", &opts).unwrap();
    assert_eq!(count(&connection, "FROM t_long"), 72);
    assert_eq!(
        column_names(&connection, "", "t_long"),
        names(&["profile_name", "timestep", "value", "year"])
    );
    let values = query_f64(
        &connection,
        "SELECT value FROM t_long ORDER BY profile_name, year, timestep",
    );
    let expected: Vec<f64> = (1..=24)
        .map(|i| 2.0 * i as f64)
        .chain((1..=24).map(|i| (i * i) as f64))
        .chain(std::iter::repeat_n(0.0, 24))
        .collect();
    assert_eq!(values, expected);

    transform_wide_to_long(&connection, "t_wide", "t_long", &opts).unwrap();
    let err = transform_wide_to_long(
        &connection,
        "t_wide",
        "t_long",
        &WideToLongOptions {
            exclude_columns: vec![],
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(matches!(err, Error::Assertion(_)));
}

#[test]
fn transform_wide_to_long_with_scenario_column() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE t_wide AS
            SELECT 1 AS scenario, 2030 AS year, i AS timestep,
                   2.0*i AS name1, i * i AS name2, 0.0 AS name3,
            FROM generate_series(1, 24) AS s(i)",
        )
        .unwrap();
    let opts = WideToLongOptions {
        exclude_columns: names(&["scenario", "year", "timestep"]),
        ..Default::default()
    };
    transform_wide_to_long(&connection, "t_wide", "t_long", &opts).unwrap();
    assert_eq!(count(&connection, "FROM t_long"), 72);
    assert_eq!(
        column_names(&connection, "", "t_long"),
        names(&["profile_name", "scenario", "timestep", "value", "year"])
    );
    transform_wide_to_long(&connection, "t_wide", "t_long", &opts).unwrap();
}

#[test]
fn cluster_with_database_schema() {
    let (period_duration, num_periods, num_rps) = (24usize, 7usize, 4usize);
    let profile_names = ["name1", "name2", "name3"];
    for schema in ["", "cluster"] {
        let connection = new_connection(
            1982,
            &profile_names,
            period_duration * num_periods,
            "",
            &ProfilesTableLayout::default(),
        );
        let mut opts = options(layout(&[], &[]), 100);
        opts.database_schema = schema.to_string();
        opts.weight_fitting_params.learning_rate = Some(0.001);
        opts.weight_fitting_params.adaptive_grad = Some(false);
        cluster(&connection, period_duration as i64, num_rps, &opts).unwrap();
        let prefix = if schema.is_empty() {
            String::new()
        } else {
            format!("{schema}.")
        };

        assert_eq!(
            column_names(&connection, schema, "rep_periods_data"),
            names(&["num_timesteps", "rep_period", "resolution"])
        );
        let q = |sql: &str| query_i64(&connection, &sql.replace("{p}", &prefix));
        assert_eq!(
            q("SELECT rep_period FROM {p}rep_periods_data ORDER BY rep_period"),
            range(1, num_rps as i64)
        );
        assert_eq!(
            q("SELECT num_timesteps FROM {p}rep_periods_data"),
            vec![period_duration as i64; num_rps]
        );
        assert!(query_f64(
            &connection,
            &format!("SELECT resolution FROM {prefix}rep_periods_data")
        )
        .iter()
        .all(|r| *r == 1.0));

        assert_eq!(
            column_names(&connection, schema, "rep_periods_mapping"),
            names(&["period", "rep_period", "weight"])
        );
        assert!(count(&connection, &format!("FROM {prefix}rep_periods_mapping")) >= 7);

        assert_eq!(
            column_names(&connection, schema, "timeframe_data"),
            names(&["num_timesteps", "period"])
        );
        assert_eq!(
            q("SELECT period FROM {p}timeframe_data ORDER BY period"),
            range(1, num_periods as i64)
        );
        assert_eq!(
            q("SELECT num_timesteps FROM {p}timeframe_data"),
            vec![period_duration as i64; num_periods]
        );

        assert_eq!(
            column_names(&connection, schema, "profiles_rep_periods"),
            names(&["profile_name", "rep_period", "timestep", "value", "year"])
        );
        let order = "ORDER BY profile_name, rep_period, timestep";
        assert_eq!(
            query_str(
                &connection,
                &format!("SELECT profile_name FROM {prefix}profiles_rep_periods {order}")
            ),
            repeat(
                &profile_names.map(String::from),
                period_duration * num_rps,
                1
            )
        );
        assert_eq!(
            q(&format!(
                "SELECT rep_period FROM {{p}}profiles_rep_periods {order}"
            )),
            repeat(
                &range(1, num_rps as i64),
                period_duration,
                profile_names.len()
            )
        );
        assert_eq!(
            q(&format!(
                "SELECT timestep FROM {{p}}profiles_rep_periods {order}"
            )),
            repeat(
                &range(1, period_duration as i64),
                1,
                profile_names.len() * num_rps
            )
        );

        cluster(&connection, period_duration as i64, num_rps, &opts).unwrap();
    }
}

#[test]
fn dummy_cluster_with_database_schema() {
    let period_duration = 24 * 7;
    let profile_names = ["name1", "name2", "name3"];
    for schema in ["", "cluster"] {
        let connection = new_connection(
            1982,
            &profile_names,
            period_duration,
            "",
            &ProfilesTableLayout::default(),
        );
        let mut opts = options(layout(&[], &[]), 100);
        opts.weight_fitting_params = WeightFittingParams::default();
        opts.database_schema = schema.to_string();
        dummy_cluster(&connection, &opts).unwrap();
        let prefix = if schema.is_empty() {
            String::new()
        } else {
            format!("{schema}.")
        };
        assert_eq!(
            column_names(&connection, schema, "rep_periods_data"),
            names(&["num_timesteps", "rep_period", "resolution"])
        );
        assert_eq!(
            column_names(&connection, schema, "rep_periods_mapping"),
            names(&["period", "rep_period", "weight"])
        );
        assert_eq!(
            column_names(&connection, schema, "profiles_rep_periods"),
            names(&["profile_name", "rep_period", "timestep", "value", "year"])
        );
        assert_eq!(
            query_i64(
                &connection,
                &format!("SELECT num_timesteps FROM {prefix}rep_periods_data")
            ),
            vec![period_duration as i64]
        );
        assert!(count(&connection, &format!("FROM {prefix}rep_periods_mapping")) >= 1);
        assert_eq!(
            query_i64(
                &connection,
                &format!(
                    "SELECT timestep FROM {prefix}profiles_rep_periods
                     ORDER BY profile_name, rep_period, timestep"
                )
            ),
            repeat(&range(1, period_duration as i64), 1, profile_names.len())
        );
        dummy_cluster(&connection, &opts).unwrap();
    }
}

#[test]
fn cluster_with_custom_layout() {
    let (period_duration, num_periods, num_rps) = (24usize, 5usize, 3usize);
    let layout = ProfilesTableLayout::builder()
        .timestep("ts")
        .value("val")
        .scenario("scn")
        .build();
    let connection = new_connection_multi_scenario_year(
        &["name1", "name2"],
        period_duration * num_periods,
        &[2020, 2025],
        &[1, 2],
        &layout,
    );
    let mut opts = options(layout, 20);
    opts.weight_fitting_params.learning_rate = Some(0.001);
    cluster(&connection, period_duration as i64, num_rps, &opts).unwrap();
    assert_eq!(
        column_names(&connection, "", "profiles_rep_periods"),
        names(&["profile_name", "rep_period", "scn", "ts", "val", "year"])
    );
    assert_eq!(
        count(&connection, "FROM profiles_rep_periods") as usize,
        2 * period_duration * num_rps * 2 * 2
    );
    assert_eq!(
        column_names(&connection, "", "rep_periods_mapping"),
        names(&["period", "rep_period", "weight", "year"])
    );
    assert!(count(&connection, "FROM rep_periods_mapping") as usize >= num_periods * 2);
}

#[test]
fn cluster_with_groups() {
    let expected_rows = YEARS.len() * SCENARIOS.len() * PROFILES.len() * NUM_RPS * PERIOD_DURATION;

    let connection = multi_connection();
    let opts = options(ProfilesTableLayout::default(), 50);
    let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
    assert_eq!(clusters.len(), YEARS.len());
    assert_eq!(
        column_names(&connection, "", "rep_periods_data"),
        names(&["num_timesteps", "rep_period", "resolution", "year"])
    );
    assert_eq!(
        query_i64(&connection, "SELECT DISTINCT year FROM rep_periods_data").len(),
        YEARS.len()
    );
    assert_eq!(
        column_names(&connection, "", "profiles_rep_periods"),
        names(&[
            "profile_name",
            "rep_period",
            "scenario",
            "timestep",
            "value",
            "year"
        ])
    );
    assert_eq!(
        count(&connection, "FROM profiles_rep_periods") as usize,
        expected_rows
    );
    cluster(
        &connection,
        PERIOD_DURATION as i64,
        NUM_RPS,
        &ClusterOptions::default(),
    )
    .unwrap();

    let connection = multi_connection();
    let opts = options(layout(&["year", "scenario"], &[]), 50);
    let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
    assert_eq!(clusters.len(), YEARS.len() * SCENARIOS.len());
    assert_eq!(
        column_names(&connection, "", "rep_periods_data"),
        names(&[
            "num_timesteps",
            "rep_period",
            "resolution",
            "scenario",
            "year"
        ])
    );
    assert_eq!(
        count(&connection, "FROM rep_periods_data") as usize,
        NUM_RPS * YEARS.len() * SCENARIOS.len()
    );
    assert_eq!(
        count(&connection, "FROM profiles_rep_periods") as usize,
        expected_rows
    );
    assert_eq!(
        count(
            &connection,
            "SELECT DISTINCT year, scenario FROM profiles_rep_periods"
        ),
        4
    );
    cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
}

#[test]
fn cluster_with_initial_representatives_default_layout() {
    // Test1.1: initial representatives for all years and scenarios.
    let connection = multi_connection();
    let mut reps = Vec::new();
    for year in YEARS {
        for scenario in SCENARIOS {
            for profile in PROFILES {
                let v = 10.0 + year as f64 * 0.1 + scenario as f64 * 0.01;
                reps.push(representative(year, Some(scenario), profile, v));
            }
        }
    }
    let mut opts = options(ProfilesTableLayout::default(), 20);
    opts.initial_representatives = concat(reps);
    let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
    assert_eq!(clusters.len(), YEARS.len());
    assert_eq!(
        count(&connection, "FROM profiles_rep_periods") as usize,
        YEARS.len() * SCENARIOS.len() * PROFILES.len() * NUM_RPS * PERIOD_DURATION
    );
    for year in YEARS {
        for scenario in SCENARIOS {
            for profile in PROFILES {
                let v = 10.0 + year as f64 * 0.1 + scenario as f64 * 0.01;
                assert!(has_value(
                    &connection,
                    &format!(
                        "year = {year} AND scenario = {scenario} AND profile_name = '{profile}'"
                    ),
                    v
                ));
            }
        }
    }

    // Test1.2: initial representatives for only one year.
    let connection = multi_connection();
    let mut reps = Vec::new();
    for scenario in SCENARIOS {
        for profile in PROFILES {
            let v = if profile == "profile_A" { 30.0 } else { 40.0 };
            reps.push(representative(2020, Some(scenario), profile, v));
        }
    }
    opts.initial_representatives = concat(reps);
    let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
    assert_eq!(clusters.len(), YEARS.len());
    assert_eq!(
        count(&connection, "FROM profiles_rep_periods WHERE year = 2020") as usize,
        SCENARIOS.len() * PROFILES.len() * NUM_RPS * PERIOD_DURATION
    );
    for scenario in SCENARIOS {
        for profile in PROFILES {
            let v = if profile == "profile_A" { 30.0 } else { 40.0 };
            assert!(has_value(
                &connection,
                &format!("year = 2020 AND scenario = {scenario} AND profile_name = '{profile}'"),
                v
            ));
        }
    }
}

#[test]
fn cluster_with_initial_representatives_groupby_year_and_scenario() {
    let connection = multi_connection();
    let mut reps = Vec::new();
    for (year, scenario, base) in [(2020, 1, 50.0), (2021, 2, 70.0)] {
        for profile in PROFILES {
            let v = base + if profile == "profile_A" { 0.0 } else { 10.0 };
            reps.push(representative(year, Some(scenario), profile, v));
        }
    }
    let mut opts = options(layout(&["year", "scenario"], &[]), 20);
    opts.initial_representatives = concat(reps);
    let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
    assert_eq!(clusters.len(), YEARS.len() * SCENARIOS.len());
    assert_eq!(
        column_names(&connection, "", "rep_periods_data"),
        names(&[
            "num_timesteps",
            "rep_period",
            "resolution",
            "scenario",
            "year"
        ])
    );
    assert_eq!(
        count(&connection, "FROM rep_periods_data") as usize,
        NUM_RPS * YEARS.len() * SCENARIOS.len()
    );
    assert_eq!(
        count(
            &connection,
            "FROM profiles_rep_periods
             WHERE (year = 2020 AND scenario = 1) OR (year = 2021 AND scenario = 2)"
        ) as usize,
        2 * NUM_RPS * PROFILES.len() * PERIOD_DURATION
    );
    for (year, scenario, base) in [(2020, 1, 50.0), (2021, 2, 70.0)] {
        for profile in PROFILES {
            let v = base + if profile == "profile_A" { 0.0 } else { 10.0 };
            assert!(has_value(
                &connection,
                &format!("year = {year} AND scenario = {scenario} AND profile_name = '{profile}'"),
                v
            ));
        }
    }
}

#[test]
fn cluster_with_initial_representatives_no_groupby() {
    let connection = new_connection(
        YEARS[0],
        &PROFILES,
        PERIOD_DURATION * NUM_PERIODS,
        "",
        &ProfilesTableLayout::default(),
    );
    let reps = concat(
        PROFILES
            .iter()
            .map(|p| {
                let v = if *p == "profile_A" { 100.0 } else { 200.0 };
                representative(YEARS[0], None, p, v)
            })
            .collect(),
    );
    let mut opts = options(layout(&[], &[]), 20);
    opts.initial_representatives = reps;
    let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
    assert_eq!(clusters.len(), 1);
    assert_eq!(
        column_names(&connection, "", "rep_periods_data"),
        names(&["num_timesteps", "rep_period", "resolution"])
    );
    assert_eq!(
        count(&connection, "FROM rep_periods_data") as usize,
        NUM_RPS
    );
    assert_eq!(
        column_names(&connection, "", "profiles_rep_periods"),
        names(&["profile_name", "rep_period", "timestep", "value", "year"])
    );
    assert_eq!(
        count(
            &connection,
            "FROM profiles_rep_periods WHERE rep_period = 2"
        ) as usize,
        PROFILES.len() * PERIOD_DURATION
    );
    for profile in PROFILES {
        let v = if profile == "profile_A" { 100.0 } else { 200.0 };
        let values = query_f64(
            &connection,
            &format!(
                "SELECT value FROM profiles_rep_periods
                 WHERE rep_period = 2 AND profile_name = '{profile}'"
            ),
        );
        assert!(!values.is_empty());
        assert!(values.iter().all(|x| (x - v).abs() < 1e-10));
    }
    cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
}

#[test]
fn cluster_with_initial_representatives_and_crossby_scenario() {
    for only_2020 in [false, true] {
        let connection = multi_connection();
        let value = |year: i64, scenario: i64, profile: &str| {
            if only_2020 {
                if profile == "profile_A" {
                    30.0
                } else {
                    40.0
                }
            } else {
                10.0 + year as f64 * 0.1 + scenario as f64 * 0.01
            }
        };
        let years: &[i64] = if only_2020 { &[2020] } else { &YEARS };
        let mut reps = Vec::new();
        for &year in years {
            for scenario in SCENARIOS {
                for profile in PROFILES {
                    reps.push(representative(
                        year,
                        Some(scenario),
                        profile,
                        value(year, scenario, profile),
                    ));
                }
            }
        }
        let mut opts = options(layout(&["year"], &["scenario"]), 20);
        opts.initial_representatives = concat(reps);
        let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
        assert_eq!(clusters.len(), YEARS.len());
        assert_eq!(
            column_names(&connection, "", "rep_periods_data"),
            names(&["num_timesteps", "rep_period", "resolution", "year"])
        );
        assert_eq!(
            count(&connection, "FROM rep_periods_data") as usize,
            NUM_RPS * YEARS.len()
        );
        check_crossby_mapping(&connection);
        assert_eq!(
            column_names(&connection, "", "profiles_rep_periods"),
            names(&["profile_name", "rep_period", "timestep", "value", "year"])
        );
        assert_eq!(
            count(&connection, "FROM profiles_rep_periods") as usize,
            YEARS.len() * PROFILES.len() * NUM_RPS * PERIOD_DURATION
        );
        for &year in years {
            for scenario in SCENARIOS {
                for profile in PROFILES {
                    assert!(has_value(
                        &connection,
                        &format!("year = {year} AND profile_name = '{profile}'"),
                        value(year, scenario, profile)
                    ));
                }
            }
        }
    }
}

#[test]
fn cluster_with_cols_to_crossby() {
    let connection = multi_connection();
    let opts = options(layout(&["year"], &["scenario"]), 50);
    let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
    assert_eq!(clusters.len(), YEARS.len());
    assert_eq!(
        column_names(&connection, "", "rep_periods_data"),
        names(&["num_timesteps", "rep_period", "resolution", "year"])
    );
    assert_eq!(
        count(&connection, "FROM rep_periods_data") as usize,
        NUM_RPS * YEARS.len()
    );
    check_crossby_mapping(&connection);
    assert_eq!(
        column_names(&connection, "", "profiles_rep_periods"),
        names(&["profile_name", "rep_period", "timestep", "value", "year"])
    );
    assert_eq!(
        count(&connection, "FROM profiles_rep_periods") as usize,
        YEARS.len() * PROFILES.len() * NUM_RPS * PERIOD_DURATION
    );
    assert_eq!(
        query_i64(
            &connection,
            "SELECT DISTINCT year FROM profiles_rep_periods ORDER BY year"
        ),
        YEARS.to_vec()
    );
    cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();

    let connection = multi_connection();
    let opts = options(layout(&[], &["year", "scenario"]), 50);
    let clusters = cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
    assert_eq!(clusters.len(), 1);
    assert_eq!(
        column_names(&connection, "", "rep_periods_data"),
        names(&["num_timesteps", "rep_period", "resolution"])
    );
    assert_eq!(
        count(&connection, "FROM rep_periods_data") as usize,
        NUM_RPS
    );
    check_crossby_mapping(&connection);
    assert_eq!(
        column_names(&connection, "", "profiles_rep_periods"),
        names(&["profile_name", "rep_period", "timestep", "value"])
    );
    assert_eq!(
        count(&connection, "FROM profiles_rep_periods") as usize,
        PROFILES.len() * NUM_RPS * PERIOD_DURATION
    );
    cluster(&connection, PERIOD_DURATION as i64, NUM_RPS, &opts).unwrap();
}
