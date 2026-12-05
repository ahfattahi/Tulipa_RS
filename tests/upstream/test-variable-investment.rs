use duckdb::Connection;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, VariableType};
use tulipa_energy_model::variables::investments::add_investment_variables;

#[test]
fn investment_variables_match_upstream_bounds_and_integrality() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE var_flows_investment
            (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER,
             investment_integer BOOLEAN, capacity DOUBLE, investment_min_limit DOUBLE, investment_max_limit DOUBLE);
         INSERT INTO var_flows_investment VALUES (1, 'source', 'sink', 2030, true, 10, 25, 45);
         CREATE TABLE var_assets_investment
            (id INTEGER, asset VARCHAR, milestone_year INTEGER, investment_integer BOOLEAN, capacity DOUBLE,
             investment_min_limit DOUBLE, investment_max_limit DOUBLE);
         INSERT INTO var_assets_investment VALUES
            (1, 'wind', 2030, false, 8, 3, 10), (2, 'solar', 2030, true, 0, 7, 9);
         CREATE TABLE var_assets_investment_energy
            (id INTEGER, asset VARCHAR, milestone_year INTEGER, investment_integer_storage_energy BOOLEAN,
             capacity_storage_energy DOUBLE, investment_min_limit_storage_energy DOUBLE, investment_max_limit_storage_energy DOUBLE);
         INSERT INTO var_assets_investment_energy VALUES (1, 'battery', 2040, false, 4, NULL, NULL);"
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let indices = add_investment_variables(&connection, &mut builder).unwrap();
    assert_eq!(
        (
            indices.flows.len(),
            indices.assets.len(),
            indices.assets_energy.len()
        ),
        (1, 2, 1)
    );
    let model = builder.build().unwrap();
    let variables = &model.variables;
    assert_eq!(
        variables[0].name,
        "flows_investment[2030,(\"source\", \"sink\")]"
    );
    assert_eq!(variables[1].name, "assets_investment[2030,wind]");
    assert_eq!(variables[3].name, "assets_investment_energy[2040,battery]");
    assert_eq!(
        (variables[0].lower, variables[0].upper, variables[0].kind),
        (3.0, 4.0, VariableType::Integer)
    );
    assert_eq!(
        (variables[1].lower, variables[1].upper, variables[1].kind),
        (0.375, 1.25, VariableType::Continuous)
    );
    assert_eq!(
        (variables[2].lower, variables[2].upper, variables[2].kind),
        (0.0, f64::INFINITY, VariableType::Integer)
    );
    assert_eq!(
        (variables[3].lower, variables[3].upper),
        (0.0, f64::INFINITY)
    );
}

#[test]
fn investment_rows_require_contiguous_indices() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE var_flows_investment
            (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER,
             investment_integer BOOLEAN, capacity DOUBLE, investment_min_limit DOUBLE, investment_max_limit DOUBLE);
         INSERT INTO var_flows_investment VALUES (2, 'source', 'sink', 2030, true, 10, 25, 45);",
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let error = add_investment_variables(&connection, &mut builder).unwrap_err();
    assert!(error.to_string().contains("var_flows_investment"));
    assert!(builder.build().unwrap().variables.is_empty());
}
