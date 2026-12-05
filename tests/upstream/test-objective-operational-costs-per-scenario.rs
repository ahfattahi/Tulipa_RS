//! Port of upstream `test/test-objective-operational-costs-per-scenario.jl`.
//!
//! `energy_problem.expressions[expr_name]` is rebuilt with the same public
//! function the compiler uses; its index table `expr_<expr_name>` is created by
//! that function. `energy_problem.model[model_name]` corresponds to the
//! compiled model's objective component of the same name.

use std::collections::BTreeMap;
use std::path::PathBuf;

use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};
use tulipa_energy_model::expressions::operational_costs::{
    flow_operational_costs, other_operational_costs, OtherOperationalCost, ScenarioCost,
};
use tulipa_energy_model::io::read_csv_folder_inferred;
use tulipa_energy_model::matrix::VariableId;

fn variable_table<'a>(compiled: &'a CompiledModel, table_name: &str) -> &'a [VariableId] {
    &compiled
        .variable_tables
        .iter()
        .find(|table| table.table_name == table_name)
        .unwrap_or_else(|| panic!("missing variable table {table_name}"))
        .variables
}

fn scenarios_and_probabilities(connection: &Connection, query: &str) -> (Vec<i64>, Vec<f64>) {
    let mut statement = connection.prepare(query).unwrap();
    statement
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .unzip()
}

/// A `JuMP.AffExpr` keyed by variable, built by adding terms in order.
fn aff_expr(terms: impl IntoIterator<Item = (VariableId, f64)>) -> BTreeMap<usize, f64> {
    let mut expression = BTreeMap::new();
    for (variable, value) in terms {
        *expression.entry(variable.0).or_insert(0.0) += value;
    }
    expression
}

#[test]
fn operational_costs_per_scenario_are_stored_in_tulipa_expression() {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder_inferred(
        &connection,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("TwoStage-StochOpt RPs per Scenario"),
    )
    .unwrap();
    let energy_problem = compile_model_with_metadata(&connection).unwrap();

    let (scenario_data_scenario, scenario_data_probability) = scenarios_and_probabilities(
        &connection,
        "SELECT scenario, probability FROM stochastic_scenario ORDER BY scenario",
    );
    let num_scenarios = scenario_data_scenario.len();

    for (expr_name, model_name) in [
        (
            "flows_operational_cost_per_scenario",
            "flows_operational_cost",
        ),
        (
            "vintage_flows_operational_cost_per_scenario",
            "vintage_flows_operational_cost",
        ),
        (
            "units_on_operational_cost_per_scenario",
            "units_on_operational_cost",
        ),
        (
            "start_up_operational_cost_per_scenario",
            "start_up_operational_cost",
        ),
        (
            "shut_down_operational_cost_per_scenario",
            "shut_down_operational_cost",
        ),
    ] {
        let expr: Vec<ScenarioCost> = match expr_name {
            "flows_operational_cost_per_scenario" => {
                flow_operational_costs(&connection, variable_table(&energy_problem, "var_flow"))
            }
            "vintage_flows_operational_cost_per_scenario" => other_operational_costs(
                &connection,
                variable_table(&energy_problem, "var_vintage_flow"),
                OtherOperationalCost::VintageFlow,
            ),
            "units_on_operational_cost_per_scenario" => other_operational_costs(
                &connection,
                variable_table(&energy_problem, "var_units_on"),
                OtherOperationalCost::UnitsOn,
            ),
            "start_up_operational_cost_per_scenario" => other_operational_costs(
                &connection,
                variable_table(&energy_problem, "var_start_up"),
                OtherOperationalCost::StartUp,
            ),
            _ => other_operational_costs(
                &connection,
                variable_table(&energy_problem, "var_shut_down"),
                OtherOperationalCost::ShutDown,
            ),
        }
        .unwrap();
        let model_expression = energy_problem
            .objective_components
            .iter()
            .find(|component| component.name == model_name)
            .unwrap_or_else(|| panic!("missing model expression {model_name}"));

        let table_name = format!("expr_{expr_name}");
        let (expr_data_scenario, expr_data_probability) = scenarios_and_probabilities(
            &connection,
            &format!("SELECT scenario, probability FROM {table_name} ORDER BY id"),
        );
        let num_rows: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table_name}"), [], |row| {
                row.get(0)
            })
            .unwrap();

        assert_eq!(num_rows, num_scenarios as i64);
        assert_eq!(expr.len(), num_scenarios);
        assert_eq!(expr_data_scenario, scenario_data_scenario);
        assert_eq!(expr_data_probability, scenario_data_probability);

        // `expr.indices` are the rows of the expression table, in id order.
        let mut statement = connection
            .prepare(&format!(
                "SELECT id, scenario, probability FROM {table_name} ORDER BY id"
            ))
            .unwrap();
        let indices: Vec<(i64, i32, f64)> = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let expected = aff_expr(indices.iter().flat_map(|&(id, scenario, probability)| {
            let cost = &expr[usize::try_from(id - 1).unwrap()];
            assert_eq!(cost.scenario, scenario);
            cost.terms
                .iter()
                .map(move |&(variable, value)| (variable, probability * value))
        }));
        assert_eq!(model_expression.constant, 0.0);
        assert_eq!(
            expected,
            aff_expr(model_expression.terms.iter().copied()),
            "{model_name}"
        );
    }
}
