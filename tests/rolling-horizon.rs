use duckdb::Connection;
use tulipa_energy_model::io::read_csv_folder_inferred;
use tulipa_energy_model::rolling_horizon::utils::validate_rolling_horizon_input;

fn connection() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder_inferred(
        &connection,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("Rolling Horizon"),
    )
    .unwrap();
    tulipa_energy_model::create_model::compile_model(&connection).unwrap();
    connection
}

#[test]
fn rolling_rejects_invalid_windows_and_missing_storage_state() {
    let connection = connection();
    assert!(validate_rolling_horizon_input(&connection, 0, 48).is_err());
    assert!(validate_rolling_horizon_input(&connection, 24, 12).is_err());
    validate_rolling_horizon_input(&connection, 24, 48).unwrap();
    connection.execute_batch("UPDATE asset_milestone SET initial_storage_level=NULL WHERE asset IN (SELECT asset FROM asset WHERE type='storage')").unwrap();
    let error = validate_rolling_horizon_input(&connection, 24, 48).unwrap_err();
    assert!(
        error.to_string().contains("initial_storage_level"),
        "{error}"
    );
}

#[cfg(feature = "highs-solver")]
#[test]
fn rolling_matches_julia_windows_and_committed_solution() {
    use tulipa_energy_model::rolling_horizon::run_rolling_horizon;
    use tulipa_energy_model::solve_model::highs::HighsSolver;

    let connection = connection();
    connection
        .execute_batch(include_str!("fixtures/rolling-stress.sql"))
        .unwrap();
    let timesteps: i32 = connection
        .query_row(
            "SELECT max(num_timesteps) FROM rep_periods_data",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let solver = HighsSolver {
        parameters: Default::default(),
    };
    let result = run_rolling_horizon(&connection, &solver, 24, 48, true, true, None).unwrap();
    assert!(result.solved);
    assert_eq!(
        connection
            .query_row(
                "SELECT max(num_timesteps) FROM rep_periods_data",
                [],
                |row| row.get::<_, i32>(0)
            )
            .unwrap(),
        timesteps
    );
    let reference = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("rolling-reference.tsv"),
    )
    .unwrap();
    for line in reference.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let (value, expected) = match fields[0] {
            "W" => {
                let id: usize = fields[1].parse().unwrap();
                let window = &result.windows[id - 1];
                assert_eq!(window.start, fields[2].parse::<i32>().unwrap());
                (window.objective.unwrap(), fields[3].parse::<f64>().unwrap())
            }
            "V" => {
                let value: f64 = connection
                    .query_row(
                        &format!("SELECT solution FROM {} WHERE id=?", fields[1]),
                        duckdb::params![fields[2].parse::<i64>().unwrap()],
                        |row| row.get(0),
                    )
                    .unwrap();
                (value, fields[3].parse::<f64>().unwrap())
            }
            "F" => {
                let value: f64 = connection.query_row(
                    "SELECT sum(solution) FROM var_flow WHERE from_asset=? AND to_asset=? AND floor((time_block_start-1)/24)::INTEGER=?",
                    duckdb::params![fields[1], fields[2], fields[3].parse::<i32>().unwrap()], |row| row.get(0),
                ).unwrap();
                (value, fields[4].parse::<f64>().unwrap())
            }
            _ => panic!("unknown reference record"),
        };
        assert!(
            (value - expected).abs() <= 1e-6 + 1e-8 * expected.abs(),
            "{line}: {value}"
        );
    }
    let missing: i64 = connection
        .query_row(
            "SELECT count(*) FROM var_flow WHERE solution IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(missing, 0);
}

#[cfg(feature = "highs-solver")]
#[test]
fn rolling_wraps_profiles_and_saves_last_partial_prefix() {
    let connection = connection();
    let solver = tulipa_energy_model::solve_model::highs::HighsSolver {
        parameters: Default::default(),
    };
    let result = tulipa_energy_model::rolling_horizon::run_rolling_horizon(
        &connection,
        &solver,
        48,
        96,
        false,
        false,
        None,
    )
    .unwrap();
    assert!(result.solved);
    assert_eq!(result.windows.len(), 4);
    assert_eq!(result.windows.last().unwrap().start, 145);
    let missing: i64 = connection
        .query_row(
            "SELECT count(*) FROM var_flow WHERE solution IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(missing, 0);
}

#[test]
fn infeasible_rolling_window_stops_without_exporting() {
    use tulipa_energy_model::matrix::SparseModel;
    use tulipa_energy_model::solve_model::{SolveResult, Solver, TerminationStatus};
    struct Infeasible;
    impl Solver for Infeasible {
        fn solve(&self, _: &SparseModel) -> Result<SolveResult, Box<dyn std::error::Error>> {
            Ok(SolveResult {
                status: TerminationStatus::Infeasible,
                solver_status: "Infeasible".into(),
                solution: None,
            })
        }
    }
    let connection = connection();
    let output = tempfile::tempdir().unwrap();
    let result = tulipa_energy_model::rolling_horizon::run_rolling_horizon(
        &connection,
        &Infeasible,
        24,
        48,
        false,
        false,
        Some(output.path()),
    )
    .unwrap();
    assert!(!result.solved);
    assert_eq!(result.status, TerminationStatus::Infeasible);
    assert_eq!(result.windows.len(), 1);
    assert_eq!(std::fs::read_dir(output.path()).unwrap().count(), 0);
}
