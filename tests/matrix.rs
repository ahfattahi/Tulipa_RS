use tulipa_energy_model::matrix::{
    Constraint, ModelBuilder, ObjectiveSense, Variable, VariableId, VariableType,
};

fn variable(name: &str, kind: VariableType) -> Variable {
    Variable {
        name: name.into(),
        lower: 0.0,
        upper: f64::INFINITY,
        objective: 1.0,
        kind,
    }
}

#[test]
fn assembles_canonical_sparse_columns() {
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 2.0).unwrap();
    let x = builder
        .add_variable(variable("x", VariableType::Continuous))
        .unwrap();
    let y = builder
        .add_variable(variable("y", VariableType::Integer))
        .unwrap();
    builder.add_objective_coefficient(x, 2.5).unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "demand".into(),
                lower: 5.0,
                upper: f64::INFINITY,
            },
            &[(y, 3.0), (x, 1.0), (x, 2.0)],
        )
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "limit".into(),
                lower: f64::NEG_INFINITY,
                upper: 10.0,
            },
            &[(x, 4.0), (y, 2.0), (y, -2.0)],
        )
        .unwrap();
    let model = builder.build().unwrap();
    assert_eq!(model.column_starts, [0, 2, 3]);
    assert_eq!(model.row_indices, [0, 1, 0]);
    assert_eq!(model.values, [3.0, 4.0, 3.0]);
    assert_eq!(model.objective_constant, 2.0);
    assert_eq!(model.variables[0].objective, 3.5);
    assert_eq!(model.variables[1].kind, VariableType::Integer);
}

#[test]
fn rejects_invalid_models_without_mutating_the_builder() {
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let x = builder
        .add_variable(variable("x", VariableType::Continuous))
        .unwrap();
    let invalid = Constraint {
        name: "invalid".into(),
        lower: 0.0,
        upper: 1.0,
    };
    assert!(builder
        .add_constraint(invalid, &[(VariableId(1), 1.0)])
        .is_err());
    let invalid = Constraint {
        name: "invalid".into(),
        lower: 0.0,
        upper: 1.0,
    };
    assert!(builder.add_constraint(invalid, &[(x, f64::NAN)]).is_err());
    assert!(builder
        .add_variable(Variable {
            lower: 2.0,
            upper: 1.0,
            ..variable("bad", VariableType::Continuous)
        })
        .is_err());
    assert!(builder
        .add_objective_terms(3.0, &[(x, 2.0), (VariableId(1), 1.0)])
        .is_err());
    let model = builder.build().unwrap();
    assert!(model.constraints.is_empty());
    assert_eq!(model.column_starts, [0, 0]);
    assert_eq!(model.objective_constant, 0.0);
    assert_eq!(model.variables[0].objective, 1.0);
}
