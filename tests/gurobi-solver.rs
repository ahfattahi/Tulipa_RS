#![cfg(feature = "gurobi-solver")]

use tulipa_energy_model::matrix::{
    Constraint, ModelBuilder, ObjectiveSense, Variable, VariableType,
};
use tulipa_energy_model::solve_model::{
    fixed_integer_duals, gurobi::GurobiSolver, Solver, TerminationStatus,
};

fn solver() -> GurobiSolver {
    let mut parameters = toml::Table::new();
    parameters.insert("OutputFlag".into(), toml::Value::Integer(0));
    GurobiSolver { parameters }
}

fn model(integer: bool) -> tulipa_energy_model::matrix::SparseModel {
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
                name: "range".into(),
                lower: 1.0,
                upper: 2.5,
            },
            &[(x, 1.0)],
        )
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "free".into(),
                lower: f64::NEG_INFINITY,
                upper: f64::INFINITY,
            },
            &[(x, 3.0)],
        )
        .unwrap();
    builder.build().unwrap()
}

#[test]
fn solves_range_and_free_rows_with_duals() {
    let result = solver().solve(&model(false)).unwrap();
    assert_eq!(result.status, TerminationStatus::Optimal);
    let solution = result.solution.unwrap();
    assert!((solution.objective - 12.0).abs() < 1e-8);
    assert!((solution.primal_columns[0] - 2.5).abs() < 1e-8);
    assert!((solution.primal_rows[1] - 7.5).abs() < 1e-8);
    let duals = solution.dual_rows.unwrap();
    assert!((duals[0] - 2.0).abs() < 1e-8);
    assert_eq!(duals[1], 0.0);
}

#[test]
fn solves_mip_without_claiming_duals() {
    let result = solver().solve(&model(true)).unwrap();
    assert_eq!(result.status, TerminationStatus::Optimal);
    let solution = result.solution.unwrap();
    assert!((solution.objective - 11.0).abs() < 1e-8);
    assert!((solution.primal_columns[0] - 2.0).abs() < 1e-8);
    assert!(solution.dual_rows.is_none());
    let (columns, rows) = fixed_integer_duals(&solver(), &model(true), &solution).unwrap();
    assert_eq!((columns.len(), rows.len()), (1, 2));
}

#[test]
fn fixed_integer_resolve_reports_nonzero_row_dual() {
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
    let incumbent = solver().solve(&model).unwrap().solution.unwrap();
    let (_, rows) = fixed_integer_duals(&solver(), &model, &incumbent).unwrap();
    assert!((rows[0] - 1.0).abs() < 1e-8);
}

#[test]
fn reports_infeasibility_and_invalid_options() {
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
        .insert("NotARealOption".into(), toml::Value::Integer(1));
    assert!(invalid.solve(&model).is_err());
}
