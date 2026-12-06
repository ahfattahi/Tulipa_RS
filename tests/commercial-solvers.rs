//! Checks each runtime-loaded solver on small models. Enable a solver's tests
//! with its feature (`gurobi-solver`, `cplex-solver` or `xpress-solver`); the
//! solver and a licence must be installed.
#![allow(dead_code, unused_imports)]

use tulipa_energy_model::matrix::{
    Constraint, ModelBuilder, ObjectiveSense, SparseModel, Variable, VariableType,
};
use tulipa_energy_model::solve_model::{fixed_integer_duals, Solver, TerminationStatus};

fn variable(name: &str, upper: f64, objective: f64, integer: bool) -> Variable {
    Variable {
        name: name.into(),
        lower: 0.0,
        upper,
        objective,
        kind: if integer {
            VariableType::Integer
        } else {
            VariableType::Continuous
        },
    }
}

fn row(name: &str, lower: f64, upper: f64) -> Constraint {
    Constraint {
        name: name.into(),
        lower,
        upper,
    }
}

/// max 2x + 7 with 1 <= x <= 2.5 and a free row 3x.
fn ranged_model(integer: bool) -> SparseModel {
    let mut builder = ModelBuilder::new(ObjectiveSense::Maximize, 7.0).unwrap();
    let x = builder
        .add_variable(variable("x", f64::INFINITY, 2.0, integer))
        .unwrap();
    builder
        .add_constraint(row("range", 1.0, 2.5), &[(x, 1.0)])
        .unwrap();
    builder
        .add_constraint(row("free", f64::NEG_INFINITY, f64::INFINITY), &[(x, 3.0)])
        .unwrap();
    builder.build().unwrap()
}

fn solves_range_and_free_rows_with_duals(solver: &dyn Solver) {
    let result = solver.solve(&ranged_model(false)).unwrap();
    assert_eq!(result.status, TerminationStatus::Optimal);
    let solution = result.solution.unwrap();
    assert!((solution.objective - 12.0).abs() < 1e-8);
    assert!((solution.primal_columns[0] - 2.5).abs() < 1e-8);
    assert!((solution.primal_rows[1] - 7.5).abs() < 1e-8);
    let duals = solution.dual_rows.unwrap();
    assert!((duals[0] - 2.0).abs() < 1e-8);
    assert_eq!(duals[1], 0.0);
}

fn solves_mip_without_claiming_duals(solver: &dyn Solver) {
    let result = solver.solve(&ranged_model(true)).unwrap();
    assert_eq!(result.status, TerminationStatus::Optimal);
    let solution = result.solution.unwrap();
    assert!((solution.objective - 11.0).abs() < 1e-8);
    assert!((solution.primal_columns[0] - 2.0).abs() < 1e-8);
    assert!(solution.dual_rows.is_none());
    let (columns, rows) = fixed_integer_duals(solver, &ranged_model(true), &solution).unwrap();
    assert_eq!((columns.len(), rows.len()), (1, 2));
}

fn fixed_integer_resolve_reports_nonzero_row_dual(solver: &dyn Solver) {
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let x = builder
        .add_variable(variable("integer", 1.0, 0.0, true))
        .unwrap();
    let y = builder
        .add_variable(variable("continuous", f64::INFINITY, 1.0, false))
        .unwrap();
    builder
        .add_constraint(row("demand", 3.0, f64::INFINITY), &[(x, 1.0), (y, 1.0)])
        .unwrap();
    let model = builder.build().unwrap();
    let incumbent = solver.solve(&model).unwrap().solution.unwrap();
    let (_, rows) = fixed_integer_duals(solver, &model, &incumbent).unwrap();
    assert!((rows[0] - 1.0).abs() < 1e-8);
}

fn infeasible_model() -> SparseModel {
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let x = builder
        .add_variable(variable("x", 1.0, 1.0, false))
        .unwrap();
    builder
        .add_constraint(row("infeasible", 2.0, f64::INFINITY), &[(x, 1.0)])
        .unwrap();
    builder.build().unwrap()
}

macro_rules! solver_tests {
    ($feature:literal, $module:ident, $solver:expr) => {
        #[cfg(feature = $feature)]
        mod $module {
            use super::*;
            use tulipa_energy_model::solve_model::$module;

            fn solver() -> impl Solver {
                $solver
            }

            #[test]
            fn finds_library_and_version() {
                let info = $module::library_info().unwrap();
                assert!(info.path.is_file());
                assert!(!info.version.is_empty());
            }

            #[test]
            fn solves_range_and_free_rows_with_duals() {
                super::solves_range_and_free_rows_with_duals(&solver());
            }

            #[test]
            fn solves_mip_without_claiming_duals() {
                super::solves_mip_without_claiming_duals(&solver());
            }

            #[test]
            fn fixed_integer_resolve_reports_nonzero_row_dual() {
                super::fixed_integer_resolve_reports_nonzero_row_dual(&solver());
            }

            #[test]
            fn reports_infeasibility() {
                let result = solver().solve(&infeasible_model()).unwrap();
                assert!(
                    matches!(
                        result.status,
                        TerminationStatus::Infeasible | TerminationStatus::InfeasibleOrUnbounded
                    ),
                    "{}",
                    result.solver_status
                );
                assert!(result.solution.is_none());
            }
        }
    };
}

solver_tests!("gurobi-solver", gurobi, {
    let mut parameters = toml::Table::new();
    parameters.insert("OutputFlag".into(), toml::Value::Integer(0));
    gurobi::GurobiSolver { parameters }
});

solver_tests!("cplex-solver", cplex, cplex::CplexSolver::default());

solver_tests!("xpress-solver", xpress, xpress::XpressSolver::default());

#[cfg(feature = "gurobi-solver")]
#[test]
fn gurobi_rejects_unknown_option() {
    use tulipa_energy_model::solve_model::gurobi::GurobiSolver;
    let mut parameters = toml::Table::new();
    parameters.insert("NotARealOption".into(), toml::Value::Integer(1));
    assert!(GurobiSolver { parameters }
        .solve(&infeasible_model())
        .is_err());
}

#[cfg(feature = "cplex-solver")]
#[test]
fn cplex_rejects_unknown_option_and_accepts_known_one() {
    use tulipa_energy_model::solve_model::cplex::CplexSolver;
    let mut parameters = toml::Table::new();
    parameters.insert("CPXPARAM_Threads".into(), toml::Value::Integer(1));
    assert!(CplexSolver {
        parameters: parameters.clone()
    }
    .solve(&infeasible_model())
    .is_ok());
    parameters.insert("NotARealOption".into(), toml::Value::Integer(1));
    assert!(CplexSolver { parameters }
        .solve(&infeasible_model())
        .is_err());
}

#[cfg(feature = "xpress-solver")]
#[test]
fn xpress_rejects_unknown_option_and_accepts_known_one() {
    use tulipa_energy_model::solve_model::xpress::XpressSolver;
    let mut parameters = toml::Table::new();
    parameters.insert("THREADS".into(), toml::Value::Integer(1));
    assert!(XpressSolver {
        parameters: parameters.clone()
    }
    .solve(&infeasible_model())
    .is_ok());
    parameters.insert("NotARealOption".into(), toml::Value::Integer(1));
    assert!(XpressSolver { parameters }
        .solve(&infeasible_model())
        .is_err());
}
