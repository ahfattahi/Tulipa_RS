//! Port of the upstream `test/test-io.jl` (TulipaClustering.jl 0.5.3).

use super::utils::*;

use duckdb::Connection;
use tulipa_clustering::{
    find_representative_periods, read_table, split_into_periods, write_clustering_result_to_tables,
    ClusteringMethod, ClusteringResult, DataTable, FindRepresentativePeriodsOptions,
    ProfilesTableLayout,
};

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
