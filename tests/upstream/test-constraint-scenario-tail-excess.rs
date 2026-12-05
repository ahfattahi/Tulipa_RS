//! Port of upstream `test/test-constraint-scenario-tail-excess.jl`.
//!
//! The first test builds its input with TulipaBuilder and `TC.cluster!`; the
//! resulting tables are frozen in
//! `tests/fixtures/tulipa-builder/scenario-tail-excess-workflow.sql` by
//! `tests/reference/tulipa-builder-fixtures.jl`, which contains the same
//! builder code (`create_scenario_tail_excess_test_problem`).
//!
//! Upstream reads the per-scenario operational costs from
//! `energy_problem.expressions`; here they are rebuilt with the same public
//! functions the compiler uses, from the compiled variables.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};
use tulipa_energy_model::expressions::conditional_value_at_risk::total_operational_cost_per_scenario;
use tulipa_energy_model::expressions::operational_costs::{
    flow_operational_costs, other_operational_costs, OtherOperationalCost, ScenarioCost,
};
use tulipa_energy_model::io::read_csv_folder_inferred;
use tulipa_energy_model::matrix::{SparseModel, VariableId};

/// Default values of upstream's `ConsScenarioTailExcessConfig` used below.
const OPERATIONAL_COST: f64 = 0.19;
const NUM_RPS: i64 = 2;

#[derive(Debug)]
struct LinearConstraint {
    terms: BTreeMap<usize, f64>,
    lower: f64,
    upper: f64,
}

/// A `JuMP.AffExpr`.
#[derive(Debug, Default, Clone)]
struct AffExpr {
    constant: f64,
    terms: BTreeMap<usize, f64>,
}

impl AffExpr {
    fn add_term(&mut self, coefficient: f64, variable: VariableId) {
        *self.terms.entry(variable.0).or_insert(0.0) += coefficient;
    }

    fn add_to_expression(&mut self, other: &AffExpr) {
        self.constant += other.constant;
        for (&variable, &value) in &other.terms {
            *self.terms.entry(variable).or_insert(0.0) += value;
        }
    }

    fn from_cost(cost: &ScenarioCost) -> Self {
        let mut expression = Self::default();
        for &(variable, value) in &cost.terms {
            expression.add_term(value, variable);
        }
        expression
    }
}

fn input_folder(case: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(case)
}

fn variable_table<'a>(compiled: &'a CompiledModel, table_name: &str) -> &'a [VariableId] {
    &compiled
        .variable_tables
        .iter()
        .find(|table| table.table_name == table_name)
        .unwrap_or_else(|| panic!("missing variable table {table_name}"))
        .variables
}

fn constraint_row(model: &SparseModel, row: usize) -> LinearConstraint {
    let mut terms = BTreeMap::new();
    for column in 0..model.variables.len() {
        for index in model.column_starts[column]..model.column_starts[column + 1] {
            if model.row_indices[index] == row {
                *terms.entry(column).or_insert(0.0) += model.values[index];
            }
        }
    }
    LinearConstraint {
        terms,
        lower: model.constraints[row].lower,
        upper: model.constraints[row].upper,
    }
}

/// Julia's default `isapprox` (rtol = sqrt(eps), atol = 0).
fn isapprox(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= f64::EPSILON.sqrt() * a.abs().max(b.abs())
}

/// `_is_constraint_equal` from upstream `test/utils.jl`. The sparse matrix stores
/// no explicit zeros, so zero coefficients are not part of the comparison.
fn is_constraint_equal(left: &LinearConstraint, right: &LinearConstraint) -> bool {
    let nonzero = |c: &LinearConstraint| -> BTreeSet<usize> {
        c.terms
            .iter()
            .filter(|(_, &value)| value != 0.0)
            .map(|(&key, _)| key)
            .collect()
    };
    let terms_equal = nonzero(left) == nonzero(right)
        && nonzero(left)
            .iter()
            .all(|key| isapprox(left.terms[key], right.terms[key]));
    let set_equal = match (
        left.lower == f64::NEG_INFINITY,
        left.upper == f64::INFINITY,
        right.lower == f64::NEG_INFINITY,
        right.upper == f64::INFINITY,
    ) {
        (true, false, true, false) => isapprox(left.upper, right.upper),
        (false, true, false, true) => isapprox(left.lower, right.lower),
        (false, false, false, false) => {
            left.lower == left.upper
                && right.lower == right.upper
                && isapprox(left.lower, right.lower)
        }
        _ => false,
    };
    if !(terms_equal && set_equal) {
        eprintln!("LEFT {left:?}\nRIGHT {right:?}");
    }
    terms_equal && set_equal
}

/// `_verify_constraint_using_id(model, cons_name, id, expected_cons)`.
fn verify_constraint_using_id(
    compiled: &CompiledModel,
    cons_name: &str,
    id: usize,
    expected_cons: &LinearConstraint,
) -> bool {
    let attachment = compiled
        .constraint_attachments
        .iter()
        .find(|attachment| attachment.name == cons_name)
        .unwrap_or_else(|| panic!("missing constraint {cons_name}"));
    let observed_cons = constraint_row(&compiled.model, attachment.rows[id - 1]);
    is_constraint_equal(expected_cons, &observed_cons)
}

/// `JuMP.@build_constraint(xi >= cost - mu)`.
fn tail_excess_constraint(xi: VariableId, cost: &AffExpr, mu: VariableId) -> LinearConstraint {
    let mut function = AffExpr::default();
    function.add_term(1.0, xi);
    for (&variable, &value) in &cost.terms {
        *function.terms.entry(variable).or_insert(0.0) -= value;
    }
    function.add_term(1.0, mu);
    LinearConstraint {
        terms: function.terms,
        lower: cost.constant,
        upper: f64::INFINITY,
    }
}

fn scenario_tail_excess_indices(connection: &Connection) -> Vec<(usize, i32)> {
    let mut statement = connection
        .prepare("SELECT id, scenario FROM cons_scenario_tail_excess ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i32>(1)?)))
        .unwrap()
        .map(|row| {
            let (id, scenario) = row.unwrap();
            (usize::try_from(id).unwrap(), scenario)
        })
        .collect()
}

fn per_scenario(costs: &[ScenarioCost]) -> HashMap<i32, AffExpr> {
    costs
        .iter()
        .map(|cost| (cost.scenario, AffExpr::from_cost(cost)))
        .collect()
}

/// `create_scenario_tail_excess_test_problem(config)`
fn create_scenario_tail_excess_test_problem() -> (Connection, CompiledModel, i64) {
    let path = input_folder("tulipa-builder").join("scenario-tail-excess-workflow.sql");
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(&std::fs::read_to_string(path).unwrap())
        .unwrap();
    let energy_problem = compile_model_with_metadata(&connection).unwrap();
    let num_scenarios: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM (SELECT DISTINCT scenario AS scenarios FROM rep_periods_mapping)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    (connection, energy_problem, num_scenarios)
}

fn create_weight_lookup(connection: &Connection) -> HashMap<(i64, i64), f64> {
    let mut statement = connection
        .prepare(
            "SELECT rep_period, scenario, COALESCE(SUM(weight), 0.0) AS weight
             FROM rep_periods_mapping
             GROUP BY milestone_year, rep_period, scenario",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                (row.get::<_, i64>(0)?, row.get::<_, i64>(1)?),
                row.get::<_, f64>(2)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn test_scenario_tail_excess_constraints_using_workflow_tb_tc_tem() {
    let (connection, energy_problem, num_scenarios) = create_scenario_tail_excess_test_problem();
    let num_rep_periods = NUM_RPS;

    let flow = variable_table(&energy_problem, "var_flow");
    let tail_excess_vars = variable_table(&energy_problem, "var_tail_excess_slack_xi");
    let threshold = variable_table(&energy_problem, "var_value_at_risk_threshold_mu");
    assert_eq!(threshold.len(), 1);
    let value_at_risk_threshold_mu = threshold[0];

    let weight_lookup = create_weight_lookup(&connection);
    let mut operational_cost_per_scenario: HashMap<i32, AffExpr> = HashMap::new();
    for scenario in 1..=num_scenarios {
        let mut expression = AffExpr::default();
        for rp in 1..=num_rep_periods {
            let weight = weight_lookup.get(&(rp, scenario)).copied().unwrap_or(0.0);
            expression.add_term(OPERATIONAL_COST * weight, flow[rp as usize - 1]);
        }
        operational_cost_per_scenario.insert(i32::try_from(scenario).unwrap(), expression);
    }
    for (table, family) in [
        ("var_units_on", OtherOperationalCost::UnitsOn),
        ("var_start_up", OtherOperationalCost::StartUp),
        ("var_shut_down", OtherOperationalCost::ShutDown),
    ] {
        let expression =
            other_operational_costs(&connection, variable_table(&energy_problem, table), family)
                .unwrap();
        for cost in &expression {
            operational_cost_per_scenario
                .get_mut(&cost.scenario)
                .unwrap()
                .add_to_expression(&AffExpr::from_cost(cost));
        }
    }

    let indices = scenario_tail_excess_indices(&connection);
    assert!(!indices.is_empty());
    for (id, scenario) in indices {
        let expected_cons = tail_excess_constraint(
            tail_excess_vars[id - 1],
            &operational_cost_per_scenario[&scenario],
            value_at_risk_threshold_mu,
        );
        assert!(verify_constraint_using_id(
            &energy_problem,
            "scenario_tail_excess",
            id,
            &expected_cons
        ));
    }
}

#[test]
fn create_scenario_tail_excess_constraints_from_case_study() {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder_inferred(
        &connection,
        input_folder("TwoStage-StochOpt RPs per Scenario"),
    )
    .unwrap();
    connection
        .execute_batch(
            "UPDATE model_parameters
             SET risk_aversion_weight_lambda = 0.1,
                 risk_aversion_confidence_level_alpha = 0.98",
        )
        .unwrap();
    let energy_problem = compile_model_with_metadata(&connection).unwrap();

    let costs = |table, family| {
        other_operational_costs(&connection, variable_table(&energy_problem, table), family)
            .unwrap()
    };
    let flows =
        flow_operational_costs(&connection, variable_table(&energy_problem, "var_flow")).unwrap();
    let vintage_flows = costs("var_vintage_flow", OtherOperationalCost::VintageFlow);
    let units_on = costs("var_units_on", OtherOperationalCost::UnitsOn);
    let start_up = costs("var_start_up", OtherOperationalCost::StartUp);
    let shut_down = costs("var_shut_down", OtherOperationalCost::ShutDown);
    let total_cost_per_scenario: Vec<AffExpr> = total_operational_cost_per_scenario([
        &flows,
        &vintage_flows,
        &units_on,
        &start_up,
        &shut_down,
    ])
    .unwrap()
    .iter()
    .map(AffExpr::from_cost)
    .collect();

    let tail_excess_vars = variable_table(&energy_problem, "var_tail_excess_slack_xi");
    let threshold = variable_table(&energy_problem, "var_value_at_risk_threshold_mu");
    assert_eq!(threshold.len(), 1);
    let value_at_risk_threshold_mu = threshold[0];

    let flows_operational_cost_per_scenario = per_scenario(&flows);
    let vintage_flows_operational_cost_per_scenario = per_scenario(&vintage_flows);
    let units_on_operational_cost_per_scenario = per_scenario(&units_on);

    let indices = scenario_tail_excess_indices(&connection);
    assert!(!indices.is_empty());
    for (id, scenario) in indices {
        let mut cost_per_scenario = AffExpr::default();
        cost_per_scenario.add_to_expression(&flows_operational_cost_per_scenario[&scenario]);
        cost_per_scenario
            .add_to_expression(&vintage_flows_operational_cost_per_scenario[&scenario]);
        cost_per_scenario.add_to_expression(&units_on_operational_cost_per_scenario[&scenario]);

        let total = &total_cost_per_scenario[id - 1];
        let keys: BTreeSet<_> = cost_per_scenario
            .terms
            .keys()
            .chain(total.terms.keys())
            .collect();
        let diff_constant = cost_per_scenario.constant - total.constant;
        assert!(
            isapprox(diff_constant, 0.0)
                && keys.iter().all(|key| isapprox(
                    cost_per_scenario.terms.get(key).copied().unwrap_or(0.0)
                        - total.terms.get(key).copied().unwrap_or(0.0),
                    0.0
                ))
        );

        let expected_cons = tail_excess_constraint(
            tail_excess_vars[id - 1],
            &cost_per_scenario,
            value_at_risk_threshold_mu,
        );
        assert!(verify_constraint_using_id(
            &energy_problem,
            "scenario_tail_excess",
            id,
            &expected_cons
        ));
    }
}

#[test]
fn dont_create_scenario_tail_excess_constraints_with_default_parameters_no_risk_aversion() {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder_inferred(&connection, input_folder("Tinier")).unwrap();
    // default parameters have risk_aversion_weight_lambda = 0.0, so no scenario tail excess constraints should be created
    let energy_problem = compile_model_with_metadata(&connection).unwrap();

    // Check that no constraints were created for scenario tail excess. Upstream
    // checks the empty `total_operational_cost_per_scenario` expression, which
    // is only built when tail excess variables exist and is only consumed by
    // these constraints.
    assert!(variable_table(&energy_problem, "var_tail_excess_slack_xi").is_empty());
    let attachment = energy_problem
        .constraint_attachments
        .iter()
        .find(|attachment| attachment.name == "scenario_tail_excess")
        .unwrap();
    assert!(attachment.rows.is_empty());

    // Check that the expr_scenario_tail_excess table is empty
    let nrow: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM (SELECT * FROM expr_scenario_tail_excess)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(nrow, 0);
}
