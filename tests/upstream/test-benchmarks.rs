//! Port of upstream `test/test-benchmarks.jl`.
//!
//! Upstream's `benchmark/benchmarks.jl` corresponds to the Rust benchmark
//! example `Comparison/scripts/rust_benchmark.rs` (`cargo run --example
//! benchmark`). The `benchmark/EU` data was not copied into this repository,
//! so it is read from an upstream checkout given by `TULIPA_UPSTREAM_DIR`.

use crate::utils::{connect, read_csv_folder, upstream_folder};
use tulipa_energy_model::data_preparation::create_internal_tables;

#[test]
#[ignore = "builds the benchmark example with a nested `cargo check --example benchmark`; \
            run with --ignored"]
fn ensuring_benchmark_loads() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = std::process::Command::new(cargo)
        .args(["check", "--quiet", "--example", "benchmark"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
#[ignore = "benchmark/EU data is not copied into the Rust repository; run with \
            TULIPA_UPSTREAM_DIR=<upstream checkout> and --ignored"]
fn ensuring_data_can_be_read_and_create_the_internal_structures() {
    let connection = connect();
    read_csv_folder(&connection, upstream_folder().join("benchmark").join("EU"));
    let result = create_internal_tables(&connection, false);
    assert!(result.is_ok(), "{result:?}");
}
