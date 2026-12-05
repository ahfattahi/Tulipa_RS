use duckdb::Connection;
use tulipa_energy_model::constraints::flows_relationships::add_flows_relationships_constraints;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn relationship_uses_overlap_ratio_and_sense() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/flow-relationships.sql"))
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
    add_flows_relationships_constraints(&connection, &mut model, &vars).unwrap();
    let model = model.build().unwrap();
    assert_eq!(model.values, [1.0, 2.0, -1.5]);
    assert_eq!(model.constraints[0].lower, 7.0);
    assert_eq!(model.constraints[0].upper, f64::INFINITY);
}

#[test]
fn relationship_reports_missing_flow() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/flow-relationships.sql"))
        .unwrap();
    connection
        .execute("DELETE FROM var_flow WHERE id = 3", [])
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..2)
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
    assert!(add_flows_relationships_constraints(&connection, &mut model, &vars).is_err());
    assert!(model.build().unwrap().constraints.is_empty());
}
