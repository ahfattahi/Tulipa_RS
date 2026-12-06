// Only the runtime-loaded solver bindings in src/solvers/ may opt in to unsafe code.
#![deny(unsafe_code)]

pub mod constraints;
#[path = "create-model.rs"]
pub mod create_model;
#[path = "data-preparation.rs"]
pub mod data_preparation;
#[path = "data-validation.rs"]
pub mod data_validation;
pub mod expressions;
#[path = "input-schemas.rs"]
pub mod input_schemas;
pub mod io;
pub mod logging;
pub mod matrix;
#[path = "model-preparation.rs"]
pub mod model_preparation;
pub mod mps;
pub mod objectives;
#[path = "rolling-horizon/mod.rs"]
pub mod rolling_horizon;
#[path = "run-scenario.rs"]
pub mod run_scenario;
#[path = "solve-model.rs"]
pub mod solve_model;
#[path = "solver-parameters.rs"]
pub mod solver_parameters;
pub mod structures;
pub mod threads;
pub mod utils;
pub mod variables;

pub use model_preparation::get_model_parameters;
pub use solver_parameters::{default_parameters, read_parameters_from_file};
