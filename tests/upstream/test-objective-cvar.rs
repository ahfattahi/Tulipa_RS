use duckdb::Connection;
use tulipa_energy_model::constraints::conditional_value_at_risk::add_scenario_tail_excess_constraints;
use tulipa_energy_model::expressions::conditional_value_at_risk::total_operational_cost_per_scenario;
use tulipa_energy_model::expressions::operational_costs::ScenarioCost;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense};
use tulipa_energy_model::objectives::conditional_value_at_risk_term::add_conditional_value_at_risk_term;
use tulipa_energy_model::variables::conditional_value_at_risk::add_conditional_value_at_risk_variables;

#[test]
fn cvar_objective_uses_scenario_probabilities_and_skips_disabled_risk() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE stochastic_scenario (scenario INTEGER, probability DOUBLE);
         INSERT INTO stochastic_scenario VALUES (1, 0.25), (2, 0.5), (3, 0.25);
         CREATE TABLE var_value_at_risk_threshold_mu (id BIGINT);
         INSERT INTO var_value_at_risk_threshold_mu VALUES (1);
         CREATE TABLE var_tail_excess_slack_xi (id BIGINT, scenario INTEGER, probability DOUBLE);
         INSERT INTO var_tail_excess_slack_xi VALUES (1, 1, 0.25), (2, 2, 0.5), (3, 3, 0.25);",
        )
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let variables = add_conditional_value_at_risk_variables(&connection, &mut model).unwrap();
    add_conditional_value_at_risk_term(&connection, &mut model, &variables, 0.0, 1.0).unwrap();
    assert!(
        add_conditional_value_at_risk_term(&connection, &mut model, &variables, 0.3, 1.0).is_err()
    );
    add_conditional_value_at_risk_term(&connection, &mut model, &variables, 0.3, 0.75).unwrap();
    let model = model.build().unwrap();
    for (variable, expected) in model.variables.iter().zip([0.3, 0.3, 0.6, 0.3]) {
        assert!((variable.objective - expected).abs() < 1e-12);
    }
}

#[test]
fn tail_excess_constraints_use_unweighted_scenario_costs() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE var_value_at_risk_threshold_mu (id BIGINT);
             INSERT INTO var_value_at_risk_threshold_mu VALUES (1);
             CREATE TABLE var_tail_excess_slack_xi (id BIGINT, scenario INTEGER);
             INSERT INTO var_tail_excess_slack_xi VALUES (1, 1), (2, 2);
             CREATE TABLE cons_scenario_tail_excess AS SELECT * FROM var_tail_excess_slack_xi;",
        )
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let variables = add_conditional_value_at_risk_variables(&connection, &mut model).unwrap();
    let family = [
        ScenarioCost {
            scenario: 1,
            probability: 0.25,
            terms: vec![(variables.threshold[0], 3.0)],
        },
        ScenarioCost {
            scenario: 2,
            probability: 0.75,
            terms: vec![(variables.threshold[0], 5.0)],
        },
    ];
    let empty = [
        ScenarioCost {
            scenario: 1,
            probability: 0.25,
            terms: vec![],
        },
        ScenarioCost {
            scenario: 2,
            probability: 0.75,
            terms: vec![],
        },
    ];
    let costs =
        total_operational_cost_per_scenario([&family, &empty, &empty, &empty, &empty]).unwrap();
    add_scenario_tail_excess_constraints(&connection, &mut model, &variables, &costs).unwrap();
    let model = model.build().unwrap();
    assert_eq!(model.constraints.len(), 2);
    assert_eq!(model.constraints[0].name, "scenario_tail_excess[1]");
    assert_eq!(model.constraints[0].lower, 0.0);
    assert_eq!(
        &model.values[model.column_starts[0]..model.column_starts[1]],
        &[-2.0, -4.0]
    );
    assert_eq!(
        &model.values[model.column_starts[1]..model.column_starts[2]],
        &[1.0]
    );
    assert_eq!(
        &model.values[model.column_starts[2]..model.column_starts[3]],
        &[1.0]
    );
    let mismatched = [ScenarioCost {
        scenario: 9,
        probability: 0.25,
        terms: vec![],
    }];
    assert!(
        total_operational_cost_per_scenario([&family, &empty, &empty, &empty, &mismatched])
            .is_err()
    );
}
