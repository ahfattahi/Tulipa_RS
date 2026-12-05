//! Port of upstream `test/test-objective-start-up-shut-down-cost.jl`.
//!
//! `energy_problem.expressions[:<transition>_operational_cost_per_scenario]` is
//! `other_operational_costs` (one cost expression per scenario), and
//! `energy_problem.model[:<transition>_operational_cost]` is the objective
//! component of the same name recorded by the model compiler.

use duckdb::Connection;
use tulipa_energy_model::create_model::compile_model_with_metadata;
use tulipa_energy_model::data_preparation::populate_with_defaults;
use tulipa_energy_model::expressions::operational_costs::{
    other_operational_costs, OtherOperationalCost,
};
use tulipa_energy_model::io::read_csv_folder;
use tulipa_energy_model::matrix::VariableId;

const INPUT_FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

/// Julia's default `isapprox`.
fn isapprox(x: f64, y: f64) -> bool {
    x == y || (x - y).abs() <= f64::EPSILON.sqrt() * x.abs().max(y.abs())
}

/// `JuMP.coefficient(expression, variable)` for an expression given as a term list.
fn coefficient(terms: &[(VariableId, f64)], variable: VariableId) -> f64 {
    terms
        .iter()
        .filter(|(id, _)| *id == variable)
        .map(|(_, value)| value)
        .sum()
}

#[test]
fn test_transition_costs_use_one_coefficient_per_commitment_event() {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder(&connection, format!("{INPUT_FOLDER}/UC-ramping")).unwrap();
    populate_with_defaults(&connection).unwrap();

    // values for testing
    let start_up_cost = 7.0;
    let shut_down_cost = 11.0;

    // update inputs for testing
    connection
        .execute_batch("UPDATE asset SET unit_commitment = '3var' WHERE asset IN ('ccgt', 'smr')")
        .unwrap();
    connection
        .execute_batch(&format!(
            "UPDATE asset_milestone SET start_up_cost = {start_up_cost}, shut_down_cost = {shut_down_cost} WHERE asset = 'ccgt'"
        ))
        .unwrap();
    connection
        .execute_batch("UPDATE rep_periods_data SET resolution = 2")
        .unwrap();

    let energy_problem = compile_model_with_metadata(&connection).unwrap();
    let variable_ids = |key: &str| -> Vec<VariableId> {
        let table_name = format!("var_{key}");
        energy_problem
            .variable_tables
            .iter()
            .find(|table| table.table_name == table_name)
            .unwrap_or_else(|| panic!("no variable table {table_name}"))
            .variables
            .clone()
    };
    let objective_component = |name: &str| {
        energy_problem
            .objective_components
            .iter()
            .find(|component| component.name == name)
    };

    for uc_transition in ["start_up", "shut_down"] {
        let (cost_value, family) = if uc_transition == "start_up" {
            (start_up_cost, OtherOperationalCost::StartUp)
        } else {
            (shut_down_cost, OtherOperationalCost::ShutDown)
        };
        let variable_table = format!("var_{uc_transition}");
        let objective_name = format!("{uc_transition}_operational_cost");
        let transition_variables = variable_ids(uc_transition);
        let scenario_expression =
            other_operational_costs(&connection, &transition_variables, family).unwrap();

        let objective = objective_component(&objective_name);
        assert!(objective.is_some());
        let objective = objective.unwrap();

        let variables: Vec<(i64, String, i32, i32, i32)> = connection
            .prepare(&format!(
                "SELECT id, asset, milestone_year, rep_period, time_block_start
                 FROM {variable_table}
                 WHERE asset = 'ccgt'
                 ORDER BY id"
            ))
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(!variables.is_empty());

        for scenario_row in &scenario_expression {
            let scenario = scenario_row.scenario;
            let probability = scenario_row.probability;
            let scenario_cost = &scenario_row.terms;
            for (id, _asset, milestone_year, rep_period, time_block_start) in &variables {
                let variable = transition_variables[usize::try_from(id - 1).unwrap()];
                let scenario_weight: f64 = connection
                    .prepare(&format!(
                        "SELECT weight
                         FROM rep_periods_mapping
                         WHERE milestone_year = {milestone_year}
                             AND rep_period = {rep_period}
                             AND scenario = '{scenario}'"
                    ))
                    .unwrap()
                    .query_map([], |row| row.get::<_, f64>(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .sum();
                let discount_factors: Vec<f64> = connection
                    .prepare(&format!(
                        "SELECT weight_for_operation_discounts
                         FROM t_objective_assets
                         WHERE asset = 'ccgt'
                             AND milestone_year = {milestone_year}"
                    ))
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect();
                assert_eq!(discount_factors.len(), 1);
                let discount_factor = discount_factors[0];
                let expected_cost = if *time_block_start == 1 {
                    0.0
                } else {
                    cost_value * scenario_weight * discount_factor
                };

                assert!(isapprox(
                    coefficient(scenario_cost, variable),
                    expected_cost
                ));
                assert!(isapprox(
                    coefficient(&objective.terms, variable),
                    probability * expected_cost
                ));
            }
        }
    }

    let n: i64 = connection
        .query_row("SELECT COUNT(*) AS n FROM obj_breakdown", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(n, 12);

    #[cfg(feature = "highs-solver")]
    {
        use tulipa_energy_model::solve_model::highs::HighsSolver;
        use tulipa_energy_model::solve_model::{save_solution, Solver};

        let mut parameters = tulipa_energy_model::default_parameters("HiGHS");
        parameters.insert("output_flag".into(), false.into());
        let result = HighsSolver { parameters }
            .solve(&energy_problem.model)
            .unwrap();
        let solution = result.solution.unwrap();
        save_solution(&connection, &energy_problem, &solution, false).unwrap();
        for uc_transition in ["start_up", "shut_down"] {
            let objective_name = format!("{uc_transition}_operational_cost");
            let objective_value: f64 = connection
                .query_row(
                    &format!("SELECT value FROM obj_breakdown WHERE name = '{objective_name}'"),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            // `JuMP.value(energy_problem.model[objective_name])`
            let component = objective_component(&objective_name).unwrap();
            let expression_value = component.constant
                + component
                    .terms
                    .iter()
                    .map(|(id, value)| value * solution.primal_columns[id.0])
                    .sum::<f64>();
            assert!(isapprox(objective_value, expression_value));
        }
    }
}
