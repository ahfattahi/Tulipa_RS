use std::error::Error;
use tulipa_energy_model::matrix::{
    ModelBuilder, ObjectiveSense, SparseModel, Variable, VariableType,
};
use tulipa_energy_model::solve_model::{
    fixed_integer_duals, Solution, SolveResult, Solver, TerminationStatus,
};

struct TestSolver {
    status: TerminationStatus,
    duals: bool,
}

impl Solver for TestSolver {
    fn solve(&self, model: &SparseModel) -> Result<SolveResult, Box<dyn Error>> {
        assert_eq!(model.variables[0].kind, VariableType::Continuous);
        assert_eq!(
            (model.variables[0].lower, model.variables[0].upper),
            (2.0, 2.0)
        );
        assert_eq!(
            (model.variables[1].lower, model.variables[1].upper),
            (0.0, 4.0)
        );
        Ok(SolveResult {
            status: self.status.clone(),
            solver_status: "test status".into(),
            solution: Some(Solution {
                objective: 0.0,
                primal_columns: vec![2.0, 0.0],
                primal_rows: vec![],
                dual_columns: self.duals.then(|| vec![1.0, 2.0]),
                dual_rows: self.duals.then(Vec::new),
            }),
        })
    }
}

#[test]
fn fixes_only_integer_columns_and_surfaces_resolve_failures() {
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    for (name, kind) in [
        ("integer", VariableType::Integer),
        ("continuous", VariableType::Continuous),
    ] {
        builder
            .add_variable(Variable {
                name: name.into(),
                lower: 0.0,
                upper: 4.0,
                objective: 0.0,
                kind,
            })
            .unwrap();
    }
    let model = builder.build().unwrap();
    let solution = Solution {
        objective: 0.0,
        primal_columns: vec![2.0 + 1e-7, 1.5],
        primal_rows: vec![],
        dual_columns: None,
        dual_rows: None,
    };
    let solver = TestSolver {
        status: TerminationStatus::Optimal,
        duals: true,
    };
    let dynamic_solver: &dyn Solver = &solver;
    assert_eq!(
        fixed_integer_duals(dynamic_solver, &model, &solution)
            .unwrap()
            .0,
        vec![1.0, 2.0]
    );
    assert_eq!(model.variables[0].kind, VariableType::Integer);
    assert_eq!(
        (model.variables[0].lower, model.variables[0].upper),
        (0.0, 4.0)
    );
    let infeasible = TestSolver {
        status: TerminationStatus::Infeasible,
        duals: true,
    };
    assert!(fixed_integer_duals(&infeasible, &model, &solution)
        .unwrap_err()
        .to_string()
        .contains("did not solve optimally"));
    let no_duals = TestSolver {
        status: TerminationStatus::Optimal,
        duals: false,
    };
    assert!(fixed_integer_duals(&no_duals, &model, &solution)
        .unwrap_err()
        .to_string()
        .contains("no column duals"));
}
