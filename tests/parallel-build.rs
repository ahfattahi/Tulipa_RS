use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_options, CompileOptions};
use tulipa_energy_model::io::read_csv_folder_inferred;

fn compiled_debug(fixture: &str, threads: usize) -> String {
    let connection = Connection::open_in_memory().unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(fixture);
    read_csv_folder_inferred(&connection, &path).unwrap();
    // DuckDB's own thread count can change row order of unordered queries, so pin it
    // and vary only the Rust worker count.
    let options = CompileOptions {
        threads,
        duckdb_threads: Some(1),
        ..CompileOptions::default()
    };
    let (compiled, _) = compile_model_with_options(&connection, &options).unwrap();
    // Debug output of f64 round-trips, so equal strings mean bitwise-equal models.
    format!("{compiled:?}")
}

#[test]
fn parallel_build_matches_serial_build() {
    for fixture in [
        "Tiny",
        "Norse",
        "Storage",
        "UC-ramping",
        "Multi-year Investments",
        "Power-flow",
        "Variable Resolution",
        "CVaR",
        "TwoStage-StochOpt RPs per Scenario",
    ] {
        let serial = compiled_debug(fixture, 1);
        let parallel = compiled_debug(fixture, 4);
        if serial != parallel {
            let at = serial
                .bytes()
                .zip(parallel.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(serial.len().min(parallel.len()));
            let context =
                |text: &str| text[at.saturating_sub(150)..(at + 150).min(text.len())].to_owned();
            panic!(
                "{fixture}: parallel build differs at byte {at}\nserial:   {}\nparallel: {}",
                context(&serial),
                context(&parallel)
            );
        }
    }
}
