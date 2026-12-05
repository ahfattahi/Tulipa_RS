use duckdb::Connection;
use tulipa_energy_model::constraints::unit_commitment_maximum_up_time::add_maximum_up_time_constraints;
use tulipa_energy_model::constraints::unit_commitment_minimum_down_time::add_minimum_down_time_constraints;
use tulipa_energy_model::constraints::unit_commitment_minimum_up_time::add_minimum_up_time_constraints;
use tulipa_energy_model::expressions::multi_year::AffineExpression;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn up_time_windows_match_julia_and_respect_asset_and_resolution() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/unit-commitment-up-time.sql"))
        .unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let variables: Vec<_> = (0..12)
        .map(|id| {
            builder
                .add_variable(Variable {
                    name: format!("x{id}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    add_minimum_up_time_constraints(&connection, &mut builder, &variables[..6], &variables[6..])
        .unwrap();
    add_maximum_up_time_constraints(&connection, &mut builder, &variables[..6], &variables[6..])
        .unwrap();
    let model = builder.build().unwrap();
    assert_eq!(model.constraints.len(), 10);
    for row in &model.constraints {
        assert_eq!((row.lower, row.upper), (f64::NEG_INFINITY, 0.0));
    }
    let coefficient = |row: usize, column: usize| {
        (model.column_starts[column]..model.column_starts[column + 1])
            .find(|&offset| model.row_indices[offset] == row)
            .map(|offset| model.values[offset])
            .unwrap_or(0.0)
    };
    for (row, expected) in [
        (2, [0., 0., -1., 0., 0., 0., 0., 1., 1., 0., 0., 0.]),
        (9, [0., 0., 0., 1., 0., 0., 0., -1., -1., -1., 0., 0.]),
        (4, [0., 0., 0., 0., -1., 0., 0., 0., 0., 0., 1., 0.]),
    ] {
        assert_eq!(
            (0..12).map(|col| coefficient(row, col)).collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn up_time_reports_missing_variable_indices() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/unit-commitment-up-time.sql"))
        .unwrap();
    connection
        .execute_batch("DELETE FROM var_units_on WHERE id = 2")
        .unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let variables: Vec<_> = (0..12)
        .map(|id| {
            builder
                .add_variable(Variable {
                    name: format!("x{id}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    assert!(add_minimum_up_time_constraints(
        &connection,
        &mut builder,
        &variables[..6],
        &variables[6..]
    )
    .is_err());
}

#[test]
fn down_time_windows_include_available_units_for_both_vintage_methods() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/unit-commitment-up-time.sql"))
        .unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..14)
        .map(|id| {
            builder
                .add_variable(Variable {
                    name: format!("x{id}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    let agg = [AffineExpression {
        constant: 2.0,
        terms: vec![(vars[12], 1.0)],
    }];
    let compact = [
        AffineExpression {
            constant: 1.0,
            terms: vec![(vars[12], 1.0)],
        },
        AffineExpression {
            constant: 3.0,
            terms: vec![(vars[13], -1.0)],
        },
    ];
    add_minimum_down_time_constraints(
        &connection,
        &mut builder,
        &vars[..6],
        &vars[6..12],
        &agg,
        &compact,
    )
    .unwrap();
    let model = builder.build().unwrap();
    assert_eq!(model.constraints.len(), 6);
    assert_eq!(model.constraints[2].upper, 2.0);
    assert_eq!(model.constraints[5].upper, 4.0);
    let coefficient = |row: usize, column: usize| {
        (model.column_starts[column]..model.column_starts[column + 1])
            .find(|&offset| model.row_indices[offset] == row)
            .map(|offset| model.values[offset])
            .unwrap_or(0.0)
    };
    for (row, expected) in [
        (2, [0., 0., 1., 0., 0., 0., 0., 1., 1., 0., 0., 0., -1., 0.]),
        (5, [0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 1., -1., 1.]),
    ] {
        assert_eq!(
            (0..14).map(|col| coefficient(row, col)).collect::<Vec<_>>(),
            expected
        );
    }
}
