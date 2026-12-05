#![cfg(feature = "highs-solver")]

use tulipa_energy_model::matrix::{
    Constraint, ModelBuilder, ObjectiveSense, Variable, VariableType,
};
use tulipa_energy_model::solve_model::{
    fixed_integer_duals, highs::HighsSolver, Solver, TerminationStatus,
};

fn model(integer: bool, upper: f64) -> tulipa_energy_model::matrix::SparseModel {
    let mut builder = ModelBuilder::new(ObjectiveSense::Maximize, 7.0).unwrap();
    let x = builder
        .add_variable(Variable {
            name: "x".into(),
            lower: 0.0,
            upper: f64::INFINITY,
            objective: 2.0,
            kind: if integer {
                VariableType::Integer
            } else {
                VariableType::Continuous
            },
        })
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "bound".into(),
                lower: 1.0,
                upper,
            },
            &[(x, 1.0)],
        )
        .unwrap();
    builder.build().unwrap()
}

fn solver() -> HighsSolver {
    HighsSolver {
        parameters: tulipa_energy_model::default_parameters("HiGHS"),
    }
}

#[test]
fn solves_continuous_model_with_duals_and_objective_constant() {
    let result = solver().solve(&model(false, 2.5)).unwrap();
    assert_eq!(result.status, TerminationStatus::Optimal);
    let solution = result.solution.unwrap();
    assert!((solution.objective - 12.0).abs() < 1e-8);
    assert!((solution.primal_columns[0] - 2.5).abs() < 1e-8);
    assert!((solution.primal_rows[0] - 2.5).abs() < 1e-8);
    assert!((solution.dual_rows.unwrap()[0] - 2.0).abs() < 1e-8);
}

#[test]
fn solves_integer_model_without_claiming_duals() {
    let result = solver().solve(&model(true, 2.5)).unwrap();
    assert_eq!(result.status, TerminationStatus::Optimal);
    let solution = result.solution.unwrap();
    assert!((solution.objective - 11.0).abs() < 1e-8);
    assert!((solution.primal_columns[0] - 2.0).abs() < 1e-8);
    assert!(solution.dual_rows.is_none());
    let (columns, rows) = fixed_integer_duals(&solver(), &model(true, 2.5), &solution).unwrap();
    assert_eq!((columns.len(), rows.len()), (1, 1));
}

#[test]
fn fixed_integer_resolve_reports_row_duals_and_rejects_bad_incumbents() {
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let x = builder
        .add_variable(Variable {
            name: "integer".into(),
            lower: 0.0,
            upper: 1.0,
            objective: 0.0,
            kind: VariableType::Integer,
        })
        .unwrap();
    let y = builder
        .add_variable(Variable {
            name: "continuous".into(),
            lower: 0.0,
            upper: f64::INFINITY,
            objective: 1.0,
            kind: VariableType::Continuous,
        })
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "demand".into(),
                lower: 3.0,
                upper: f64::INFINITY,
            },
            &[(x, 1.0), (y, 1.0)],
        )
        .unwrap();
    let model = builder.build().unwrap();
    let mut incumbent = solver().solve(&model).unwrap().solution.unwrap();
    let (_, rows) = fixed_integer_duals(&solver(), &model, &incumbent).unwrap();
    assert!((rows[0] - 1.0).abs() < 1e-8);
    incumbent.primal_columns[0] = 0.5;
    assert!(fixed_integer_duals(&solver(), &model, &incumbent).is_err());
    incumbent.primal_columns[0] = f64::NAN;
    assert!(fixed_integer_duals(&solver(), &model, &incumbent).is_err());
    incumbent.primal_columns.clear();
    assert!(fixed_integer_duals(&solver(), &model, &incumbent).is_err());
}

#[test]
fn reports_infeasible_and_invalid_options() {
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let x = builder
        .add_variable(Variable {
            name: "x".into(),
            lower: 0.0,
            upper: 1.0,
            objective: 1.0,
            kind: VariableType::Continuous,
        })
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "infeasible".into(),
                lower: 2.0,
                upper: f64::INFINITY,
            },
            &[(x, 1.0)],
        )
        .unwrap();
    let model = builder.build().unwrap();
    let result = solver().solve(&model).unwrap();
    assert_eq!(result.status, TerminationStatus::Infeasible);
    assert!(result.solution.is_none());
    let mut invalid = solver();
    invalid
        .parameters
        .insert("not_a_real_option".into(), toml::Value::Boolean(true));
    assert!(invalid
        .solve(&model)
        .unwrap_err()
        .to_string()
        .contains("not_a_real_option"));
}
