use duckdb::Connection;
use tulipa_energy_model::constraints::conditional_value_at_risk::add_scenario_tail_excess_constraints;
use tulipa_energy_model::expressions::conditional_value_at_risk::total_operational_cost_per_scenario;
use tulipa_energy_model::expressions::operational_costs::{
    flow_operational_costs, other_operational_costs, OtherOperationalCost,
};
use tulipa_energy_model::matrix::{
    ModelBuilder, ObjectiveSense, Variable, VariableId, VariableType,
};
use tulipa_energy_model::objectives::{
    flows_operational_cost::add_flows_operational_cost,
    start_up_shut_down_operational_cost::add_start_up_shut_down_operational_cost,
    units_on_operational_cost::add_units_on_operational_cost,
    vintage_flows_operational_cost::add_vintage_flows_operational_cost,
};
use tulipa_energy_model::variables::conditional_value_at_risk::add_conditional_value_at_risk_variables;

#[test]
fn flow_costs_preserve_scenario_weights_profiles_and_empty_scenarios() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/operational-costs.sql"))
        .unwrap();
    let costs = flow_operational_costs(&connection, &[VariableId(0), VariableId(1), VariableId(2)])
        .unwrap();
    assert_eq!(costs.len(), 3);
    assert_eq!(
        costs
            .iter()
            .map(|s| (s.scenario, s.probability))
            .collect::<Vec<_>>(),
        vec![(1, 0.25), (2, 0.5), (3, 0.25)]
    );
    for (scenario, expected) in costs.iter().take(2).zip([[21.0, 9.0], [3.5, 1.5]]) {
        assert_eq!(scenario.terms.len(), 2);
        for (i, ((id, cost), expected)) in scenario.terms.iter().zip(expected).enumerate() {
            assert_eq!(*id, VariableId(i));
            assert!((*cost - expected).abs() < 1e-12);
        }
    }
    assert!(costs[2].terms.is_empty());
}

#[test]
fn missing_profiles_default_to_one_and_invalid_indices_fail() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/operational-costs.sql"))
        .unwrap();
    connection
        .execute("DELETE FROM profiles_rep_periods", [])
        .unwrap();
    let costs = flow_operational_costs(&connection, &[VariableId(0), VariableId(1), VariableId(2)])
        .unwrap();
    assert!((costs[0].terms[0].1 - 9.0).abs() < 1e-12);
    assert!(flow_operational_costs(&connection, &[VariableId(0)]).is_err());
}

#[test]
fn vintage_commitment_and_transition_costs_match_reference() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/operational-costs.sql"))
        .unwrap();
    for (family, variables, id, expected) in [
        (
            OtherOperationalCost::VintageFlow,
            vec![VariableId(0)],
            VariableId(0),
            [24.0, 4.0],
        ),
        (
            OtherOperationalCost::UnitsOn,
            vec![VariableId(1)],
            VariableId(1),
            [9.6, 1.6],
        ),
        (
            OtherOperationalCost::StartUp,
            vec![VariableId(2), VariableId(3)],
            VariableId(3),
            [16.8, 2.8],
        ),
        (
            OtherOperationalCost::ShutDown,
            vec![VariableId(4), VariableId(5)],
            VariableId(5),
            [26.4, 4.4],
        ),
    ] {
        let costs = other_operational_costs(&connection, &variables, family).unwrap();
        for (scenario, expected) in costs.iter().take(2).zip(expected) {
            assert_eq!(scenario.terms.len(), 1);
            assert_eq!(scenario.terms[0].0, id);
            assert!((scenario.terms[0].1 - expected).abs() < 1e-12);
        }
        assert!(costs[2].terms.is_empty());
    }
}
#[test]
fn expected_operational_costs_include_probability_and_risk_weight() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/operational-costs.sql"))
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let variables: Vec<_> = (0..9)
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
    let flow = flow_operational_costs(&connection, &variables[0..3]).unwrap();
    let vintage = other_operational_costs(
        &connection,
        &variables[3..4],
        OtherOperationalCost::VintageFlow,
    )
    .unwrap();
    let units =
        other_operational_costs(&connection, &variables[4..5], OtherOperationalCost::UnitsOn)
            .unwrap();
    let startup =
        other_operational_costs(&connection, &variables[5..7], OtherOperationalCost::StartUp)
            .unwrap();
    let shutdown = other_operational_costs(
        &connection,
        &variables[7..9],
        OtherOperationalCost::ShutDown,
    )
    .unwrap();
    add_flows_operational_cost(&mut model, &flow, 0.3).unwrap();
    add_vintage_flows_operational_cost(&mut model, &vintage, 0.3).unwrap();
    add_units_on_operational_cost(&mut model, &units, 0.3).unwrap();
    add_start_up_shut_down_operational_cost(&mut model, &startup, 0.3).unwrap();
    add_start_up_shut_down_operational_cost(&mut model, &shutdown, 0.3).unwrap();
    let model = model.build().unwrap();
    for (variable, expected) in model
        .variables
        .iter()
        .zip([4.9, 2.1, 0.0, 5.6, 2.24, 0.0, 3.92, 0.0, 6.16])
    {
        assert!((variable.objective - expected).abs() < 1e-12);
    }
}

#[test]
fn tail_excess_combines_all_cost_families_like_julia() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/operational-costs.sql"))
        .unwrap();
    connection.execute_batch(
            "CREATE TABLE var_value_at_risk_threshold_mu (id BIGINT);
             INSERT INTO var_value_at_risk_threshold_mu VALUES (1);
             CREATE TABLE var_tail_excess_slack_xi AS
                SELECT ROW_NUMBER() OVER (ORDER BY scenario) AS id, scenario FROM stochastic_scenario;
             CREATE TABLE cons_scenario_tail_excess AS SELECT * FROM var_tail_excess_slack_xi;"
        ).unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..9)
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
    let risk = add_conditional_value_at_risk_variables(&connection, &mut model).unwrap();
    let flow = flow_operational_costs(&connection, &vars[0..3]).unwrap();
    let vintage =
        other_operational_costs(&connection, &vars[3..4], OtherOperationalCost::VintageFlow)
            .unwrap();
    let units =
        other_operational_costs(&connection, &vars[4..5], OtherOperationalCost::UnitsOn).unwrap();
    let startup =
        other_operational_costs(&connection, &vars[5..7], OtherOperationalCost::StartUp).unwrap();
    let shutdown =
        other_operational_costs(&connection, &vars[7..9], OtherOperationalCost::ShutDown).unwrap();
    let totals =
        total_operational_cost_per_scenario([&flow, &vintage, &units, &startup, &shutdown])
            .unwrap();
    add_scenario_tail_excess_constraints(&connection, &mut model, &risk, &totals).unwrap();
    let model = model.build().unwrap();
    let coefficient = |var: VariableId, row: usize| {
        (model.column_starts[var.0]..model.column_starts[var.0 + 1])
            .find(|&index| model.row_indices[index] == row)
            .map(|index| model.values[index])
            .unwrap_or(0.0)
    };
    for (i, expected) in [-21.0, -9.0, 0.0, -24.0, -9.6, 0.0, -16.8, 0.0, -26.4]
        .iter()
        .enumerate()
    {
        assert!((coefficient(vars[i], 0) - expected).abs() < 1e-12);
        assert_eq!(coefficient(risk.threshold[0], 0), 1.0);
        assert_eq!(coefficient(risk.tail_excess[0], 0), 1.0);
        assert!((coefficient(vars[6], 1) + 2.8).abs() < 1e-12);
    }
}
