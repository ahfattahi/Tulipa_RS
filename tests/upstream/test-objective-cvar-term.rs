//! Port of upstream `test/test-objective-cvar-term.jl`.
//!
//! `energy_problem.model[:conditional_value_at_risk_term]` corresponds to the
//! compiled model's `conditional_value_at_risk_term` objective component, which
//! holds the raw (unweighted) expression.

use std::path::PathBuf;

use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};
use tulipa_energy_model::io::read_csv_folder_inferred;
use tulipa_energy_model::matrix::{ObjectiveComponent, VariableId};

fn tinier() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder_inferred(
        &connection,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("Tinier"),
    )
    .unwrap();
    connection
}

fn variable_table<'a>(compiled: &'a CompiledModel, table_name: &str) -> &'a [VariableId] {
    &compiled
        .variable_tables
        .iter()
        .find(|table| table.table_name == table_name)
        .unwrap_or_else(|| panic!("missing variable table {table_name}"))
        .variables
}

fn model_expression<'a>(compiled: &'a CompiledModel, name: &str) -> Option<&'a ObjectiveComponent> {
    compiled
        .objective_components
        .iter()
        .find(|component| component.name == name)
}

/// `JuMP.coefficient(expression, variable)`.
fn coefficient(expression: &ObjectiveComponent, variable: VariableId) -> f64 {
    expression
        .terms
        .iter()
        .filter(|(id, _)| *id == variable)
        .map(|(_, value)| value)
        .sum()
}

/// Julia's default `isapprox` (rtol = sqrt(eps), atol = 0).
fn isapprox(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= f64::EPSILON.sqrt() * a.abs().max(b.abs())
}

fn obj_breakdown_rows(connection: &Connection) -> i64 {
    connection
        .query_row(
            "SELECT COUNT(*) FROM (SELECT * FROM obj_breakdown
             WHERE name = 'conditional_value_at_risk_term')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn create_objective_function_term_for_conditional_value_at_risk_from_test_case() {
    let connection = tinier();

    let lambda = 0.1;
    let alpha = 0.98;
    let probability_scenario_1 = 0.6;
    let probability_scenario_2 = 0.4;

    // Create model parameters table with risk aversion parameters to trigger scenario tail excess constraints
    connection
        .execute_batch(&format!(
            "UPDATE model_parameters
             SET risk_aversion_weight_lambda = {lambda},
                 risk_aversion_confidence_level_alpha = {alpha}"
        ))
        .unwrap();

    // Create stochastic_scenario table with probabilities for each scenario
    connection
        .execute_batch(&format!(
            "CREATE TABLE stochastic_scenario (description VARCHAR, probability DOUBLE, scenario BIGINT);
             INSERT INTO stochastic_scenario VALUES
                ('scenario_1', {probability_scenario_1}, 1),
                ('scenario_2', {probability_scenario_2}, 2);"
        ))
        .unwrap();

    let energy_problem = compile_model_with_metadata(&connection).unwrap();

    // The expression for the CVaR term should be added to the objective function.
    let cvar_expr = model_expression(&energy_problem, "conditional_value_at_risk_term")
        .expect("conditional_value_at_risk_term");

    // Check that it is in the obj_breakdown table
    assert_eq!(obj_breakdown_rows(&connection), 1);

    // Check that the expression in the model is correct
    let threshold = variable_table(&energy_problem, "var_value_at_risk_threshold_mu");
    assert_eq!(threshold.len(), 1);
    let value_at_risk_threshold_mu = threshold[0];
    let tail_excess_slack_xi = variable_table(&energy_problem, "var_tail_excess_slack_xi");

    assert_eq!(cvar_expr.constant, 0.0);
    assert!(isapprox(
        coefficient(cvar_expr, value_at_risk_threshold_mu),
        1.0
    ));
    assert!(isapprox(
        coefficient(cvar_expr, tail_excess_slack_xi[0]),
        probability_scenario_1 / (1.0 - alpha)
    ));
    assert!(isapprox(
        coefficient(cvar_expr, tail_excess_slack_xi[1]),
        probability_scenario_2 / (1.0 - alpha)
    ));
}

#[test]
fn dont_create_objective_function_term_for_conditional_value_at_risk() {
    let connection = tinier();
    // default parameters have risk_aversion_weight_lambda = 0.0, so no variable  should be created
    let energy_problem = compile_model_with_metadata(&connection).unwrap();

    // The expression for the CVaR term should not be added to the objective function.
    // So, the the expression in the model should not exist
    assert!(model_expression(&energy_problem, "conditional_value_at_risk_term").is_none());

    // Check that it is not in the obj_breakdown table
    assert_eq!(obj_breakdown_rows(&connection), 0);
}
