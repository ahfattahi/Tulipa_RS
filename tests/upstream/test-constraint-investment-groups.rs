//! Port of upstream `test/test-constraint-investment-groups.jl`.
//!
//! Upstream builds the inputs with TulipaBuilder and `TC.dummy_cluster!`; the
//! resulting tables are frozen in `tests/fixtures/tulipa-builder/*.sql` by
//! `tests/reference/tulipa-builder-fixtures.jl`, which contains the same
//! builder code (`create_investment_group_problem`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, AffineExpression, MultiYearExpressions, MultiYearVariables,
};
use tulipa_energy_model::matrix::{SparseModel, VariableId};

/// A linear constraint `terms (sense) rhs`, mirroring a JuMP constraint object.
#[derive(Debug)]
struct LinearConstraint {
    terms: BTreeMap<usize, f64>,
    lower: f64,
    upper: f64,
}

#[derive(Debug, Default, Clone)]
struct LinearExpression {
    constant: f64,
    terms: BTreeMap<usize, f64>,
}

impl LinearExpression {
    fn add_scaled(&mut self, coefficient: f64, expression: &AffineExpression) {
        self.constant += coefficient * expression.constant;
        for &(variable, value) in &expression.terms {
            *self.terms.entry(variable.0).or_insert(0.0) += coefficient * value;
        }
    }

    fn add_term(&mut self, coefficient: f64, variable: VariableId) {
        *self.terms.entry(variable.0).or_insert(0.0) += coefficient;
    }

    /// `JuMP.@build_constraint(expression <= rhs)` etc.: constants move to the set.
    fn build_constraint(self, sense: &str, rhs: f64) -> LinearConstraint {
        let rhs = rhs - self.constant;
        let (lower, upper) = match sense {
            "<=" => (f64::NEG_INFINITY, rhs),
            ">=" => (rhs, f64::INFINITY),
            "==" => (rhs, rhs),
            _ => panic!("unknown sense {sense}"),
        };
        LinearConstraint {
            terms: self.terms,
            lower,
            upper,
        }
    }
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

/// `create_investment_group_problem`: load the builder output, then
/// `populate_with_defaults!` and `create_model!` (both done by the compiler).
fn create_investment_group_problem(name: &str) -> (Connection, CompiledModel) {
    let connection = fixture(name);
    let compiled = compile_model_with_metadata(&connection).unwrap();
    (connection, compiled)
}

fn variable_table<'a>(compiled: &'a CompiledModel, table_name: &str) -> &'a [VariableId] {
    &compiled
        .variable_tables
        .iter()
        .find(|table| table.table_name == table_name)
        .unwrap_or_else(|| panic!("missing variable table {table_name}"))
        .variables
}

/// `ep.expressions[:available_asset_units_*_vintage_method]`, rebuilt from the
/// compiled model's variables and the tables left on the connection.
fn available_units_expressions(
    connection: &Connection,
    compiled: &CompiledModel,
) -> MultiYearExpressions {
    create_multi_year_expressions(
        connection,
        &MultiYearVariables {
            assets_investment: variable_table(compiled, "var_assets_investment"),
            assets_decommission: variable_table(compiled, "var_assets_decommission"),
            assets_investment_energy: variable_table(compiled, "var_assets_investment_energy"),
            assets_decommission_energy: variable_table(compiled, "var_assets_decommission_energy"),
            flows_investment: variable_table(compiled, "var_flows_investment"),
            flows_decommission: variable_table(compiled, "var_flows_decommission"),
        },
    )
    .unwrap()
}

fn expression_ids(connection: &Connection, table: &str, asset: &str, year: i32) -> Vec<usize> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT id FROM {table} WHERE asset = ? AND milestone_year = ? ORDER BY id"
        ))
        .unwrap();
    statement
        .query_map(duckdb::params![asset, year], |row| row.get::<_, i64>(0))
        .unwrap()
        .map(|id| usize::try_from(id.unwrap()).unwrap())
        .collect()
}

/// `_get_cons_object(ep.model, name)`: the attached rows, in index order.
fn get_cons_object(compiled: &CompiledModel, name: &str) -> Vec<LinearConstraint> {
    let attachment = compiled
        .constraint_attachments
        .iter()
        .find(|attachment| attachment.name == name)
        .unwrap_or_else(|| panic!("missing constraint {name}"));
    attachment
        .rows
        .iter()
        .map(|&row| constraint_row(&compiled.model, row))
        .collect()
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
    if nonzero(left) != nonzero(right) {
        eprintln!("LEFT {left:?}\nRIGHT {right:?}");
        return false;
    }
    let terms_equal = nonzero(left)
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

const AGGREGATED: &str = "expr_available_asset_units_aggregated_vintage_method";
const COMPACT: &str = "expr_available_asset_units_compact_vintage_method";

#[test]
fn constraints_for_investment_groups() {
    let (con, ep) =
        create_investment_group_problem("investment-groups-constraints-for-investment-groups");

    let var_assets_investment = variable_table(&ep, "var_assets_investment");
    let var_lookup: BTreeMap<(String, i32), VariableId> = {
        let mut statement = con
            .prepare("SELECT id, asset, milestone_year FROM var_assets_investment")
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i32>(2)?,
                ))
            })
            .unwrap()
            .map(|row| {
                let (id, asset, year) = row.unwrap();
                ((asset, year), var_assets_investment[id as usize - 1])
            })
            .collect()
    };
    let var = |asset: &str, year: i32| var_lookup[&(asset.to_owned(), year)];
    let expressions = available_units_expressions(&con, &ep);
    let expr_available_asset_units_aggregated = &expressions.assets_aggregated;
    let expr_available_asset_units_compact = &expressions.assets_compact;
    let aggregated_ids = expression_ids(&con, AGGREGATED, "producer1", 2050);
    let compact_ids = expression_ids(&con, COMPACT, "producer3", 2050);
    assert!(!aggregated_ids.is_empty());
    assert!(!compact_ids.is_empty());

    let mut expected_cons_lookup = BTreeMap::new();
    let mut e = LinearExpression::default();
    e.add_term(3.14, var("producer1", 2030));
    e.add_term(6.66, var("producer2", 2030));
    expected_cons_lookup.insert(
        ("group1".to_owned(), 2030),
        e.build_constraint("<=", 7700.0),
    );
    let mut e = LinearExpression::default();
    e.add_term(2.51, var("producer2", 2050));
    expected_cons_lookup.insert(
        ("group1".to_owned(), 2050),
        e.build_constraint(">=", 3300.0),
    );
    let mut e = LinearExpression::default();
    e.add_term(0.73, var("producer1", 2030));
    expected_cons_lookup.insert(
        ("group2".to_owned(), 2030),
        e.build_constraint("==", 1234.0),
    );
    let mut e = LinearExpression::default();
    for &id in &aggregated_ids {
        e.add_scaled(2.0, &expr_available_asset_units_aggregated[id - 1]);
    }
    for &id in &compact_ids {
        e.add_scaled(4.2, &expr_available_asset_units_compact[id - 1]);
    }
    expected_cons_lookup.insert(("group3".to_owned(), 2050), e.build_constraint("<=", 987.0));
    // No group4, because invest_method is none

    let observed_cons = get_cons_object(&ep, "investment_group");
    let mut observed_cons_lookup = BTreeMap::new();
    let mut statement = con
        .prepare("SELECT id, name, milestone_year FROM cons_group_investment")
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i32>(2)?,
            ))
        })
        .unwrap();
    for row in rows {
        let (id, name, year) = row.unwrap();
        observed_cons_lookup.insert((name, year), &observed_cons[id as usize - 1]);
    }
    assert_eq!(
        observed_cons_lookup.keys().collect::<BTreeSet<_>>(),
        expected_cons_lookup.keys().collect::<BTreeSet<_>>()
    );
    for (key, observed_cons) in &observed_cons_lookup {
        assert!(is_constraint_equal(
            &expected_cons_lookup[key],
            observed_cons
        ));
    }
}

#[test]
fn available_unit_group_constraints_aggregate_compact_vintages() {
    let (connection, ep) =
        create_investment_group_problem("investment-groups-aggregate-compact-vintages");

    let expressions = available_units_expressions(&connection, &ep);
    let aggregated_ids = expression_ids(&connection, AGGREGATED, "aggregated_asset", 2050);
    let compact_ids = expression_ids(&connection, COMPACT, "compact_asset", 2050);
    let observed = get_cons_object(&ep, "investment_group");
    assert_eq!(observed.len(), 1);
    let mut e = LinearExpression::default();
    for &id in &aggregated_ids {
        e.add_scaled(2.0, &expressions.assets_aggregated[id - 1]);
    }
    for &id in &compact_ids {
        e.add_scaled(3.0, &expressions.assets_compact[id - 1]);
    }
    let expected_constraint = e.build_constraint("<=", 100.0);
    assert!(is_constraint_equal(&expected_constraint, &observed[0]));
}

#[test]
fn available_unit_group_constraints_aggregate_only() {
    let (connection, ep) = create_investment_group_problem("investment-groups-aggregate-only");

    let expressions = available_units_expressions(&connection, &ep);
    let aggregated_id = |asset: &str| {
        *expression_ids(&connection, AGGREGATED, asset, 2050)
            .last()
            .unwrap()
    };
    let observed = get_cons_object(&ep, "investment_group");
    assert_eq!(observed.len(), 1);
    let mut e = LinearExpression::default();
    e.add_scaled(
        2.0,
        &expressions.assets_aggregated[aggregated_id("aggregated_asset_1") - 1],
    );
    e.add_scaled(
        3.0,
        &expressions.assets_aggregated[aggregated_id("aggregated_asset_2") - 1],
    );
    let expected_constraint = e.build_constraint("<=", 100.0);
    assert!(is_constraint_equal(&expected_constraint, &observed[0]));
}

#[test]
fn available_unit_group_constraints_compact_only() {
    let (connection, ep) = create_investment_group_problem("investment-groups-compact-only");

    let expressions = available_units_expressions(&connection, &ep);
    let group_milestone_year = 2050;
    let memberships = [("compact_asset_1", 2.0), ("compact_asset_2", 3.0)];
    let mut e = LinearExpression::default();
    for (asset, coefficient) in memberships {
        for id in expression_ids(&connection, COMPACT, asset, group_milestone_year) {
            e.add_scaled(coefficient, &expressions.assets_compact[id - 1]);
        }
    }
    let observed = get_cons_object(&ep, "investment_group");
    assert_eq!(observed.len(), 1);
    let expected_constraint = e.build_constraint("<=", 100.0);
    assert!(is_constraint_equal(&expected_constraint, &observed[0]));
}
