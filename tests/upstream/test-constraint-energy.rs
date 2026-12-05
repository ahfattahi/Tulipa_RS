use duckdb::Connection;
use tulipa_energy_model::constraints::energy::add_energy_constraints;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn energy_limits_use_weighted_flow_duration_and_profile_sum() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/energy.sql"))
        .unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let flows: Vec<_> = (0..3)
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
    add_energy_constraints(&connection, &mut builder, &flows).unwrap();
    let model = builder.build().unwrap();
    assert_eq!(
        model
            .constraints
            .iter()
            .map(|row| (row.lower, row.upper))
            .collect::<Vec<_>>(),
        [
            (f64::NEG_INFINITY, 200.),
            (f64::NEG_INFINITY, 30.),
            (40., f64::INFINITY),
            (10., f64::INFINITY)
        ]
    );
    let mut coefficients = [[0.0; 3]; 4];
    for column in 0..3 {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            coefficients[model.row_indices[offset]][column] = model.values[offset];
        }
    }
    assert_eq!(
        coefficients,
        [[1.5, 1.25, 0.], [0., 0., 2.], [1.5, 1.25, 0.], [0., 0., 2.]]
    );
}
