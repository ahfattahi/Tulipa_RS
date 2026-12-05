//! Port of upstream `test/test-objective-profiles.jl`.
//!
//! Upstream builds the inputs with TulipaBuilder and `TC.dummy_cluster!`; the
//! resulting tables are frozen in `tests/fixtures/tulipa-builder/profiles-*.sql`
//! by `tests/reference/tulipa-builder-fixtures.jl`, which contains the same
//! builder code (`profiles_full_run` and `profiles_two_flows`).
//!
//! `JuMP.AffExpr` equality (`==`) is checked exactly on the constant and the
//! per-variable coefficients.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;

use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};
use tulipa_energy_model::data_validation::DataValidationError;
use tulipa_energy_model::matrix::VariableId;

#[derive(Debug, PartialEq)]
struct AffExpr {
    constant: f64,
    terms: BTreeMap<usize, f64>,
}

impl AffExpr {
    fn new() -> Self {
        Self {
            constant: 0.0,
            terms: BTreeMap::new(),
        }
    }

    fn add_term(&mut self, variable: VariableId, coefficient: f64) {
        *self.terms.entry(variable.0).or_insert(0.0) += coefficient;
    }
}

/// A row of `var_flow.indices` with its JuMP variable.
struct FlowIndex {
    from_asset: String,
    time_block: std::ops::RangeInclusive<usize>,
    variable: VariableId,
}

struct FullRun {
    var_flow: Vec<FlowIndex>,
    observed: AffExpr,
}

fn fixture(name: &str) -> Connection {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("tulipa-builder")
        .join(format!("{name}.sql"));
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(&std::fs::read_to_string(path).unwrap())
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

/// Load the builder output, then `populate_with_defaults!`, `EnergyProblem` and
/// `create_model!` (all done by the compiler).
fn full_run(name: &str) -> Result<FullRun, Box<dyn Error>> {
    let connection = fixture(name);
    let energy_problem = compile_model_with_metadata(&connection)?;

    let variables = variable_table(&energy_problem, "var_flow");
    let mut statement = connection
        .prepare(
            "SELECT id, from_asset, time_block_start, time_block_end FROM var_flow ORDER BY id",
        )
        .unwrap();
    let var_flow = statement
        .query_map([], |row| {
            let id: i64 = row.get(0)?;
            let start: i64 = row.get(2)?;
            let end: i64 = row.get(3)?;
            Ok(FlowIndex {
                from_asset: row.get(1)?,
                time_block: start as usize..=end as usize,
                variable: variables[(id - 1) as usize],
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();

    let component = energy_problem
        .objective_components
        .iter()
        .find(|component| component.name == "flows_operational_cost")
        .expect("flows_operational_cost");
    let mut observed = AffExpr::new();
    observed.constant = component.constant;
    for &(variable, value) in &component.terms {
        observed.add_term(variable, value);
    }
    Ok(FullRun { var_flow, observed })
}

/// `Statistics.mean(commodity_price_profile[p])`
fn mean(profile: &[f64], partition: &std::ops::RangeInclusive<usize>) -> f64 {
    let values = &profile[partition.start() - 1..*partition.end()];
    values.iter().sum::<f64>() / values.len() as f64
}

/// `sum(flow_lookup[i] * length(partitions[i]) * cost(i) for i in keys(partitions))`
fn expected_cost<'a>(
    flows: impl IntoIterator<Item = &'a FlowIndex>,
    cost: impl Fn(&FlowIndex) -> f64,
) -> AffExpr {
    let mut expected = AffExpr::new();
    for flow in flows {
        let length = flow.time_block.clone().count() as f64;
        expected.add_term(flow.variable, length * cost(flow));
    }
    // Julia's `sum` over an empty generator throws.
    assert!(!expected.terms.is_empty());
    expected
}

#[test]
fn commodity_price_part_of_flows_operational_cost_is_correct() {
    let commodity_price = 3.14;
    let producer_efficiency = 0.95;
    let operational_cost = 6.66;
    let commodity_price_profile: Vec<f64> = (1..=6).map(f64::from).collect();

    // Without commodity_price
    let run = full_run("profiles-commodity-price-none").unwrap();
    let expected = expected_cost(&run.var_flow, |_| operational_cost);
    assert_eq!(expected, run.observed);

    // Traditional commodity_price
    let run = full_run("profiles-commodity-price-traditional").unwrap();
    let expected = expected_cost(&run.var_flow, |_| {
        commodity_price / producer_efficiency + operational_cost
    });
    assert_eq!(expected, run.observed);

    // Profile only, (default commodity_price = 0.0)
    let error = full_run("profiles-commodity-price-profile-only")
        .err()
        .expect("expected a DataValidationException");
    assert!(
        error.downcast_ref::<DataValidationError>().is_some(),
        "{error}"
    );

    // Profile and commodity_price = 3.14
    let run = full_run("profiles-commodity-price-and-profile").unwrap();
    let expected = expected_cost(&run.var_flow, |flow| {
        let commodity_price_agg =
            commodity_price * mean(&commodity_price_profile, &flow.time_block);
        commodity_price_agg / producer_efficiency + operational_cost
    });
    assert_eq!(expected, run.observed);
}

#[test]
fn commodity_price_part_of_flows_operational_cost_when_one_flow_has_profiles_and_the_other_doesnt()
{
    let commodity_price = [3.14, 1.23];
    let producer_efficiency = [0.95, 0.99];
    let operational_cost = [6.66, 9.11];
    let commodity_price_profile: Vec<f64> = (1..=6).map(f64::from).collect();

    let run = full_run("profiles-one-flow-with-profile").unwrap();
    let flows_of = |producer: usize| {
        run.var_flow
            .iter()
            .filter(move |flow| flow.from_asset == format!("Producer{producer}"))
    };

    let expected1 = expected_cost(flows_of(1), |_| {
        commodity_price[0] / producer_efficiency[0] + operational_cost[0]
    });
    let expected2 = expected_cost(flows_of(2), |flow| {
        let commodity_price_agg =
            commodity_price[1] * mean(&commodity_price_profile, &flow.time_block);
        commodity_price_agg / producer_efficiency[1] + operational_cost[1]
    });

    let mut expected = expected1;
    for (variable, value) in expected2.terms {
        *expected.terms.entry(variable).or_insert(0.0) += value;
    }
    assert_eq!(expected, run.observed);
}
