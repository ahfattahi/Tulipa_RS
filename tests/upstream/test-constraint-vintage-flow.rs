use duckdb::Connection;
use tulipa_energy_model::constraints::vintage_flow::add_vintage_flow_sum_constraints;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn vintage_flows_sum_to_aggregate_flow() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/vintage-flow-constraint.sql"))
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..3)
        .map(|i| {
            model
                .add_variable(Variable {
                    name: format!("x{i}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    add_vintage_flow_sum_constraints(&connection, &mut model, &vars[0..1], &vars[1..3]).unwrap();
    let model = model.build().unwrap();
    assert_eq!(model.constraints.len(), 1);
    assert_eq!(model.values, [-1.0, 1.0, 1.0]);
    assert_eq!(model.constraints[0].lower, 0.0);
    assert_eq!(model.constraints[0].upper, 0.0);
}
