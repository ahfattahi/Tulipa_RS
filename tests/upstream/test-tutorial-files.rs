//! Port of upstream `test/test-tutorial-files.jl`.
//!
//! The tutorial inputs live in upstream `docs/src/10-tutorials/my-awesome-energy-system`
//! and were not copied into the Rust repository, so every test reads them
//! from an upstream checkout given by `TULIPA_UPSTREAM_DIR` and is ignored by
//! default. Tutorials 4, 5 and 9 additionally cluster the profiles with
//! TulipaClustering.jl, which has no Rust port.
#![cfg(feature = "highs-solver")]

use std::path::PathBuf;

use crate::utils::highs::{objective_value, run_default_scenario, run_scenario_with};
use crate::utils::{connect, tulipa_io_read_csv_folder, upstream_folder};
use duckdb::Connection;
use toml::Value;
use tulipa_energy_model::data_preparation::populate_with_defaults;

fn tutorial_input_folder() -> PathBuf {
    upstream_folder()
        .join("docs")
        .join("src")
        .join("10-tutorials")
        .join("my-awesome-energy-system")
}

fn tutorial_connection(folder: &str, preprocess: impl FnOnce(&Connection)) -> Connection {
    let connection = connect();
    tulipa_io_read_csv_folder(&connection, tutorial_input_folder().join(folder));
    preprocess(&connection);
    populate_with_defaults(&connection).unwrap();
    connection
}

/// `_cluster_tutorial_4!`, `_cluster_tutorial_5!` and `_cluster_tutorial_9!`
/// call `TulipaClustering.transform_wide_to_long!` and `TulipaClustering.cluster!`
/// (convex hull, cosine distance, 4/12/16 representative periods of 24 steps).
fn cluster_tutorial(_connection: &Connection) {
    unimplemented!("TulipaClustering.cluster! has no Rust port");
}

fn check_objective(connection: &Connection, expected: f64) {
    let energy_problem = run_default_scenario(connection);
    assert_approx!(objective_value(&energy_problem), expected, atol = 1e-5);
    // populate_with_defaults shouldn't change the solution
    populate_with_defaults(connection).unwrap();
    let energy_problem = run_default_scenario(connection);
    assert_approx!(objective_value(&energy_problem), expected, atol = 1e-5);
}

#[test]
#[ignore = "tutorial inputs are not copied; run with TULIPA_UPSTREAM_DIR and --ignored"]
fn tutorial_1_objective_value() {
    let connection = tutorial_connection("tutorial-1", |_| {});
    check_objective(&connection, 2.175768638386125e8);
}

#[test]
#[ignore = "tutorial inputs are not copied; run with TULIPA_UPSTREAM_DIR and --ignored"]
fn tutorial_2_objective_value() {
    let connection = tutorial_connection("tutorial-2", |_| {});
    check_objective(&connection, 1.4854146333461672e8);
}

#[test]
#[ignore = "tutorial inputs are not copied; run with TULIPA_UPSTREAM_DIR and --ignored"]
fn tutorial_3_objective_value() {
    let connection = tutorial_connection("tutorial-3", |_| {});
    check_objective(&connection, 1.4854146333461672e8);
}

#[test]
#[ignore = "requires TulipaClustering.cluster!, which has no Rust port"]
fn tutorial_4_objective_value() {
    let connection = tutorial_connection("tutorial-4", cluster_tutorial);
    check_objective(&connection, 1.6628272019781297e8);
}

#[test]
#[ignore = "requires TulipaClustering.cluster!, which has no Rust port"]
fn tutorial_5_objective_value() {
    let connection = tutorial_connection("tutorial-5", cluster_tutorial);
    check_objective(&connection, 3.3675960187027e8);
}

#[test]
#[ignore = "tutorial inputs are not copied; run with TULIPA_UPSTREAM_DIR and --ignored"]
fn tutorial_6_simple_method_objective_value() {
    let connection = tutorial_connection("tutorial-6-simple-method", |_| {});
    check_objective(&connection, 8511709.40963);
}

#[test]
#[ignore = "tutorial inputs are not copied; run with TULIPA_UPSTREAM_DIR and --ignored"]
fn tutorial_6_compact_method_objective_value() {
    let connection = tutorial_connection("tutorial-6-compact-method", |_| {});
    check_objective(&connection, 8629317.65966);
}

#[test]
#[ignore = "requires TulipaClustering.cluster!, which has no Rust port"]
fn tutorial_9_objective_value() {
    let connection = tutorial_connection("tutorial-9", cluster_tutorial);
    check_objective(&connection, 531.19287);
}

#[test]
#[ignore = "tutorial inputs are not copied; run with TULIPA_UPSTREAM_DIR and --ignored"]
fn tutorial_cvar_objective_value() {
    let connection = tutorial_connection("tutorial-cvar", |_| {});
    check_objective(&connection, 39700.0);
}

#[test]
#[ignore = "tutorial inputs are not copied; run with TULIPA_UPSTREAM_DIR and --ignored"]
fn tutorial_unit_commitment_objective_value() {
    let connection = tutorial_connection("tutorial-uc", |_| {});
    let optimizer_parameters = [
        ("output_flag", Value::Boolean(false)),
        ("mip_rel_gap", Value::Float(0.0)),
    ];
    let energy_problem = run_scenario_with(&connection, &optimizer_parameters);
    assert_approx!(
        objective_value(&energy_problem),
        4074890.963479,
        atol = 1e-5
    );
    populate_with_defaults(&connection).unwrap();
    let energy_problem = run_scenario_with(&connection, &optimizer_parameters);
    assert_approx!(
        objective_value(&energy_problem),
        4074890.963479,
        atol = 1e-5
    );
}
