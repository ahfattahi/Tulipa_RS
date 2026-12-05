use duckdb::Connection;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};
use tulipa_energy_model::objectives::assets_investment_cost::add_assets_investment_cost;
use tulipa_energy_model::objectives::flows_investment_cost::add_flows_investment_cost;
use tulipa_energy_model::objectives::storage_assets_energy_investment_cost::add_storage_assets_energy_investment_cost;

#[test]
fn investment_costs_use_discount_cost_and_capacity() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE var_assets_investment (id INTEGER, asset VARCHAR, milestone_year INTEGER);
         INSERT INTO var_assets_investment VALUES (1, 'a', 2030);
         CREATE TABLE var_assets_investment_energy AS SELECT * FROM var_assets_investment;
         CREATE TABLE var_flows_investment (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER);
         INSERT INTO var_flows_investment VALUES (1, 'a', 'b', 2030);
         CREATE TABLE t_objective_assets (asset VARCHAR, milestone_year INTEGER, weight_for_asset_investment_discount DOUBLE, investment_cost DOUBLE, capacity DOUBLE, weight_for_asset_investment_energy_discount DOUBLE, investment_cost_storage_energy DOUBLE, capacity_storage_energy DOUBLE);
         INSERT INTO t_objective_assets VALUES ('a', 2030, 0.8, 10, 4, 0.9, 20, 2);
         CREATE TABLE t_objective_flows (from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, weight_for_flow_investment_discount DOUBLE, investment_cost DOUBLE, capacity DOUBLE);
         INSERT INTO t_objective_flows VALUES ('a', 'b', 2030, 0.7, 30, 5);",
    ).unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let mut ids = Vec::new();
    for i in 0..3 {
        ids.push(
            model
                .add_variable(Variable {
                    name: format!("v{i}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap(),
        );
    }
    add_assets_investment_cost(&connection, &mut model, &ids[0..1]).unwrap();
    add_flows_investment_cost(&connection, &mut model, &ids[1..2]).unwrap();
    add_storage_assets_energy_investment_cost(&connection, &mut model, &ids[2..3]).unwrap();
    let model = model.build().unwrap();
    for (variable, expected) in model.variables.iter().zip([32.0, 105.0, 36.0]) {
        assert!((variable.objective - expected).abs() < 1e-12);
    }
}
