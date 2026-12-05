use duckdb::Connection;
use tulipa_energy_model::constraints::capacity::add_limit_decommission_compact_constraints;
use tulipa_energy_model::expressions::multi_year::AffineExpression;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn compact_decommission_limits_apply_vintage_availability() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/decommission-limit.sql"))
        .unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..2)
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
    let expressions = [
        AffineExpression {
            constant: 4.0,
            terms: vec![(vars[0], 1.0), (vars[1], -1.0)],
        },
        AffineExpression {
            constant: 3.0,
            terms: vec![(vars[1], -1.0)],
        },
    ];
    add_limit_decommission_compact_constraints(&connection, &mut builder, &expressions).unwrap();
    let model = builder.build().unwrap();
    assert_eq!(
        model
            .constraints
            .iter()
            .map(|row| row.lower)
            .collect::<Vec<_>>(),
        [-4., -3.]
    );
    assert_eq!(model.column_starts, [0, 1, 3]);
    assert_eq!(model.row_indices, [0, 0, 1]);
    assert_eq!(model.values, [1., -1., -1.]);
}
