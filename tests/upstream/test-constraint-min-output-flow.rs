use duckdb::Connection;
use tulipa_energy_model::constraints::min_output_flow::add_min_output_flow_without_unit_commitment_constraints;
use tulipa_energy_model::expressions::multi_year::AffineExpression;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn minimum_output_uses_capacity_coefficients_and_vintage_availability() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/min-output-flow.sql"))
        .unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..6)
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
    let aggregated = [AffineExpression {
        constant: 2.0,
        terms: vec![(vars[4], 1.0)],
    }];
    let compact = [
        AffineExpression {
            constant: 1.0,
            terms: vec![(vars[4], 1.0)],
        },
        AffineExpression {
            constant: 3.0,
            terms: vec![(vars[5], -1.0)],
        },
    ];
    add_min_output_flow_without_unit_commitment_constraints(
        &connection,
        &mut builder,
        &vars[..4],
        &aggregated,
        &compact,
    )
    .unwrap();
    let model = builder.build().unwrap();
    assert_eq!(
        model
            .constraints
            .iter()
            .map(|row| row.lower)
            .collect::<Vec<_>>(),
        [80., 100.]
    );
    let mut coefficients = [[0.0; 6]; 2];
    for column in 0..6 {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            coefficients[model.row_indices[offset]][column] = model.values[offset];
        }
    }
    assert_eq!(
        coefficients,
        [[1., 0., 2., 0., -40., 0.], [0., 0., 0., 1., -25., 25.]]
    );
}
