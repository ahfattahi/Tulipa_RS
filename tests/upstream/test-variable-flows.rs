use duckdb::Connection;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense};
use tulipa_energy_model::variables::flows::{add_flow_variables, add_vintage_flow_variables};

#[test]
fn flow_variables_use_upstream_bounds_and_index_order() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE var_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO var_flow VALUES
           (2, 'compact', 'sink', 2030, 1, 1, 2),
           (1, 'source', 'sink', 2030, 1, 1, 2),
           (3, 'transport', 'sink', 2030, 1, 1, 2);
         CREATE TABLE flow (from_asset VARCHAR, to_asset VARCHAR, is_transport BOOLEAN);
         INSERT INTO flow VALUES ('source', 'sink', false), ('compact', 'sink', false), ('transport', 'sink', true);
         CREATE TABLE asset (asset VARCHAR, vintage_method VARCHAR);
         INSERT INTO asset VALUES ('source', 'aggregated'), ('compact', 'compact_efficiencies'), ('transport', 'aggregated');",
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids = add_flow_variables(&connection, &mut builder).unwrap();
    assert_eq!(ids.len(), 3);
    let model = builder.build().unwrap();
    assert_eq!(model.variables[0].name, "flow[(source,sink),2030,1,1:2]");
    assert_eq!(model.variables[0].lower, 0.0);
    assert_eq!(model.variables[1].lower, f64::NEG_INFINITY);
    assert_eq!(model.variables[2].lower, f64::NEG_INFINITY);
}

#[test]
fn vintage_flows_keep_commission_year_and_transport_bounds() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE var_vintage_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, commission_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO var_vintage_flow VALUES
           (2, 'transport', 'sink', 2030, 2025, 1, 1, 2),
           (1, 'source', 'sink', 2030, 2020, 1, 1, 2);
         CREATE TABLE flow (from_asset VARCHAR, to_asset VARCHAR, is_transport BOOLEAN);
         INSERT INTO flow VALUES ('source', 'sink', false), ('transport', 'sink', true);",
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids = add_vintage_flow_variables(&connection, &mut builder).unwrap();
    assert_eq!(ids.len(), 2);
    let model = builder.build().unwrap();
    assert_eq!(
        model.variables[0].name,
        "vintage_flow[(source,sink),2030,2020,1,1:2]"
    );
    assert_eq!(model.variables[0].lower, 0.0);
    assert_eq!(model.variables[1].lower, f64::NEG_INFINITY);
}
