//! Port of upstream `test/test-pipeline.jl`.
//!
//! The Rust port has no `EnergyProblem` struct nor separate
//! `compute_variables_indices`/`prepare_profiles_structure`/`create_model`
//! entry points: `compile_model_with_metadata` performs those steps (after
//! defaults population and `create_internal_tables`), so both upstream
//! pipelines map onto it.
#![cfg(feature = "highs-solver")]

use crate::utils::highs::solver;
use crate::utils::{
    connect, create_connection_from_dict, input_folder, read_csv_folder, simplest_data,
};
use tulipa_energy_model::create_model::{compile_model_with_metadata, compile_model_with_timings};
use tulipa_energy_model::data_preparation::{create_internal_tables, populate_with_defaults};
use tulipa_energy_model::io::export_solution_to_csv_files;
use tulipa_energy_model::run_scenario::run_scenario;
use tulipa_energy_model::solve_model::{fixed_integer_duals, save_solution, Solver};

#[test]
fn test_pipeline_from_beginning_to_end_with_energy_problem_struct() {
    let dir = input_folder().join("Tiny");
    let connection = connect();
    read_csv_folder(&connection, dir);
    // EnergyProblem(connection) + create_model!
    let compiled = compile_model_with_metadata(&connection).unwrap();
    // solve_model!
    let solver = solver(&[]);
    let mut solution = solver.solve(&compiled.model).unwrap().solution.unwrap();
    // save_solution!(energy_problem; compute_duals = true)
    if solution.dual_rows.is_none() {
        let (columns, rows) = fixed_integer_duals(&solver, &compiled.model, &solution).unwrap();
        solution.dual_columns = Some(columns);
        solution.dual_rows = Some(rows);
    }
    save_solution(&connection, &compiled, &solution, true).unwrap();
    export_solution_to_csv_files(&connection, tempfile::tempdir().unwrap().path()).unwrap();
}

fn run_full_pipeline_test(input_name: &str) -> bool {
    // Data loading
    let dir = input_folder().join(input_name);
    let connection = connect();
    read_csv_folder(&connection, dir);

    // Internal data and structures pre-model
    create_internal_tables(&connection, false).unwrap();

    // Indices, profiles and model (validation already ran above)
    let (compiled, _) = compile_model_with_timings(&connection, true).unwrap();

    // Solve model
    let solver = solver(&[]);
    let mut solution = solver.solve(&compiled.model).unwrap().solution.unwrap();
    if solution.dual_rows.is_none() {
        let (columns, rows) = fixed_integer_duals(&solver, &compiled.model, &solution).unwrap();
        solution.dual_columns = Some(columns);
        solution.dual_rows = Some(rows);
    }
    save_solution(&connection, &compiled, &solution, true).unwrap();
    let output_dir = tempfile::tempdir().unwrap();
    export_solution_to_csv_files(&connection, output_dir.path()).unwrap();
    true
}

#[test]
fn test_pipeline_from_beginning_to_end_without_energy_problem_struct_tiny() {
    assert!(run_full_pipeline_test("Tiny"));
}

#[test]
fn test_pipeline_from_beginning_to_end_without_energy_problem_struct_norse() {
    assert!(run_full_pipeline_test("Norse"));
}

#[test]
fn test_pipeline_from_beginning_to_end_without_energy_problem_struct_variable_resolution() {
    assert!(run_full_pipeline_test("Variable Resolution"));
}

#[test]
fn test_pipeline_from_beginning_to_end_without_energy_problem_struct_multi_year_investments() {
    assert!(run_full_pipeline_test("Multi-year Investments"));
}

#[test]
fn test_pipeline_starting_with_simplest_data_and_using_populate_with_defaults() {
    // Most basic version of data
    let connection = create_connection_from_dict(&simplest_data());

    // Fix missing columns
    populate_with_defaults(&connection).unwrap();

    // Test that it doesn't fail
    let output_folder = tempfile::tempdir().unwrap();
    run_scenario(&connection, &solver(&[]), Some(output_folder.path()), true).unwrap();
}
