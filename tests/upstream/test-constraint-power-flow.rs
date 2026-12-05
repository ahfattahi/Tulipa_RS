use duckdb::Connection;
use tulipa_energy_model::constraints::power_flow::add_dc_power_flow_constraints;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn power_flow_uses_containing_variable_blocks() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/power-flow.sql"))
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids: Vec<_> = (0..4)
        .map(|i| {
            model
                .add_variable(Variable {
                    name: format!("x{i}"),
                    lower: f64::NEG_INFINITY,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    add_dc_power_flow_constraints(&connection, &mut model, &ids[0..1], &ids[1..4]).unwrap();
    let model = model.build().unwrap();
    assert_eq!(model.column_starts, [0, 2, 4, 5, 6]);
    assert_eq!(model.row_indices, [0, 1, 0, 1, 0, 1]);
    assert_eq!(model.values, [0.2, 0.2, -100.0, -100.0, 100.0, 100.0]);
    assert!(model
        .constraints
        .iter()
        .all(|row| row.lower == 0.0 && row.upper == 0.0));
}

#[test]
fn power_flow_rejects_missing_or_ambiguous_indices() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/power-flow.sql"))
        .unwrap();
    connection
        .execute("DELETE FROM var_electricity_angle WHERE id = 3", [])
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids: Vec<_> = (0..4)
        .map(|i| {
            model
                .add_variable(Variable {
                    name: format!("x{i}"),
                    lower: f64::NEG_INFINITY,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    assert!(add_dc_power_flow_constraints(&connection, &mut model, &ids[..1], &ids[1..]).is_err());
    assert!(model.build().unwrap().constraints.is_empty());
}
