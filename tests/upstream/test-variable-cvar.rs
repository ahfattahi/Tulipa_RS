use duckdb::Connection;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, VariableType};
use tulipa_energy_model::variables::conditional_value_at_risk::add_conditional_value_at_risk_variables;

#[test]
fn risk_variables_use_upstream_scenario_names_and_bounds() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE var_value_at_risk_threshold_mu (id INTEGER);
         INSERT INTO var_value_at_risk_threshold_mu VALUES (1);
         CREATE TABLE var_tail_excess_slack_xi (id INTEGER, scenario INTEGER);
         INSERT INTO var_tail_excess_slack_xi VALUES (2, 9), (1, 4);",
        )
        .unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids = add_conditional_value_at_risk_variables(&connection, &mut builder).unwrap();
    let model = builder.build().unwrap();
    let actual = [
        &model.variables[ids.threshold[0].0],
        &model.variables[ids.tail_excess[0].0],
        &model.variables[ids.tail_excess[1].0],
    ];
    assert_eq!(
        actual.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
        [
            "value_at_risk_threshold_mu",
            "tail_excess_slack_xi[4]",
            "tail_excess_slack_xi[9]"
        ]
    );
    assert!(actual
        .iter()
        .all(|v| v.lower == 0.0 && v.upper == f64::INFINITY && v.kind == VariableType::Continuous));
}
