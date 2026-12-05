use duckdb::Connection;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, VariableType};
use tulipa_energy_model::variables::power_flow::add_power_flow_variables;
use tulipa_energy_model::variables::unit_commitment::{
    add_start_up_and_shut_down_variables, add_unit_commitment_variables,
};

#[test]
fn commitment_and_angles_match_julia_bounds_types_and_names() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE var_units_on (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, unit_commitment_integer BOOLEAN);
         INSERT INTO var_units_on VALUES (1, 'a', 2030, 1, 1, 2, true), (2, 'b', 2030, 1, 3, 4, false);
         CREATE TABLE var_start_up AS SELECT * FROM var_units_on WHERE id = 1;
         CREATE TABLE var_shut_down AS SELECT * FROM var_units_on WHERE id = 1;
         CREATE TABLE var_electricity_angle AS SELECT id, asset, milestone_year, rep_period, time_block_start, time_block_end FROM var_units_on WHERE id = 1;"
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let on = add_unit_commitment_variables(&connection, &mut builder).unwrap();
    let (start, shut) = add_start_up_and_shut_down_variables(&connection, &mut builder).unwrap();
    let angle = add_power_flow_variables(&connection, &mut builder).unwrap();
    let model = builder.build().unwrap();
    let integer = &model.variables[on[0].0];
    let continuous = &model.variables[on[1].0];
    assert_eq!(
        (integer.name.as_str(), integer.lower, integer.kind),
        ("units_on[a,2030,1,1:2]", 0.0, VariableType::Integer)
    );
    assert_eq!(
        (continuous.name.as_str(), continuous.kind),
        ("units_on[b,2030,1,3:4]", VariableType::Continuous)
    );
    assert_eq!(model.variables[start[0].0].name, "start_up[a,2030,1,1:2]");
    assert_eq!(model.variables[shut[0].0].name, "shut_down[a,2030,1,1:2]");
    assert_eq!(
        model.variables[angle[0].0].name,
        "electricity_angle[a,2030,1,1:2]"
    );
    assert_eq!(model.variables[angle[0].0].lower, f64::NEG_INFINITY);
}
