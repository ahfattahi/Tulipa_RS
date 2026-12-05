use duckdb::Connection;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, VariableType};
use tulipa_energy_model::variables::decommission::add_decommission_variables;

#[test]
fn decommission_variables_match_upstream_names_and_integrality() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE var_assets_decommission (id INTEGER, asset VARCHAR, milestone_year INTEGER, commission_year INTEGER, investment_integer BOOLEAN);
         INSERT INTO var_assets_decommission VALUES (1, 'wind', 2040, 2030, true);
         CREATE TABLE var_flows_decommission (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, commission_year INTEGER, investment_integer BOOLEAN);
         INSERT INTO var_flows_decommission VALUES (1, 'source', 'sink', 2040, 2030, false);
         CREATE TABLE var_assets_decommission_energy (id INTEGER, asset VARCHAR, milestone_year INTEGER, commission_year INTEGER, investment_integer_storage_energy BOOLEAN);
         INSERT INTO var_assets_decommission_energy VALUES (1, 'battery', 2040, 2030, true);",
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids = add_decommission_variables(&connection, &mut builder).unwrap();
    let model = builder.build().unwrap();
    let actual = [
        (
            &model.variables[ids.assets[0].0],
            "assets_decommission[wind,2040,2030]",
            VariableType::Integer,
        ),
        (
            &model.variables[ids.flows[0].0],
            "flows_decommission[(\"source\", \"sink\"),2040,2030]",
            VariableType::Continuous,
        ),
        (
            &model.variables[ids.assets_energy[0].0],
            "assets_decommission_energy[battery,2040,2030]",
            VariableType::Integer,
        ),
    ];
    for (variable, name, kind) in actual {
        assert_eq!(
            (
                variable.name.as_str(),
                variable.lower,
                variable.upper,
                variable.kind
            ),
            (name, 0.0, f64::INFINITY, kind)
        );
    }
}
