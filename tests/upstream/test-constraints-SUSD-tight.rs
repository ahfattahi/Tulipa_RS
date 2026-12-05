//! Port of upstream `test/test-constraints-SUSD-tight.jl`.
//!
//! JuMP constraint objects are compared through the built sparse rows: the
//! expected constraints are built like `JuMP.@build_constraint` (all terms on
//! the left-hand side, the constant moved to the set).

use std::collections::BTreeMap;
use std::ops::{Add, Mul, Sub};

use duckdb::Connection;
use tulipa_energy_model::constraints::unit_commitment_logic::add_uc_logic_constraints;
use tulipa_energy_model::matrix::{
    ModelBuilder, ObjectiveSense, SparseModel, Variable, VariableId, VariableType,
};
use tulipa_energy_model::variables::unit_commitment::{
    add_start_up_and_shut_down_variables, add_unit_commitment_variables,
};

// ---------------------------------------------------------------------------
// Private ports of the CommonSetup helpers (test/utils.jl)
// ---------------------------------------------------------------------------

/// Affine expression in the model's columns (a `JuMP.AffExpr`).
#[derive(Clone, Debug, Default)]
struct Expr {
    terms: BTreeMap<usize, f64>,
    constant: f64,
}

impl Expr {
    fn variable(id: VariableId) -> Self {
        Self {
            terms: BTreeMap::from([(id.0, 1.0)]),
            constant: 0.0,
        }
    }
}

impl From<f64> for Expr {
    fn from(constant: f64) -> Self {
        Self {
            terms: BTreeMap::new(),
            constant,
        }
    }
}

impl<T: Into<Expr>> Add<T> for Expr {
    type Output = Expr;
    fn add(mut self, rhs: T) -> Expr {
        let rhs = rhs.into();
        for (column, value) in rhs.terms {
            *self.terms.entry(column).or_insert(0.0) += value;
        }
        self.constant += rhs.constant;
        self
    }
}

impl<T: Into<Expr>> Sub<T> for Expr {
    type Output = Expr;
    fn sub(self, rhs: T) -> Expr {
        self + (-1.0) * rhs.into()
    }
}

impl Mul<Expr> for f64 {
    type Output = Expr;
    fn mul(self, mut rhs: Expr) -> Expr {
        rhs.terms.values_mut().for_each(|value| *value *= self);
        rhs.constant *= self;
        rhs
    }
}

#[derive(Clone, Copy, Debug)]
enum Set {
    LessThan(f64),
    GreaterThan(f64),
    EqualTo(f64),
}

/// A `JuMP.ScalarConstraint`.
#[derive(Clone, Debug)]
struct ConstraintObject {
    terms: BTreeMap<usize, f64>,
    set: Set,
}

/// `JuMP.@build_constraint(lhs == rhs)`
fn build_eq(lhs: Expr, rhs: impl Into<Expr>) -> ConstraintObject {
    let function = lhs - rhs.into();
    ConstraintObject {
        terms: function.terms,
        set: Set::EqualTo(-function.constant),
    }
}

/// Julia's default `isapprox`.
fn isapprox(x: f64, y: f64) -> bool {
    x == y || (x - y).abs() <= f64::EPSILON.sqrt() * x.abs().max(y.abs())
}

fn is_set_approx(left: Set, right: Set) -> bool {
    match (left, right) {
        (Set::LessThan(a), Set::LessThan(b))
        | (Set::GreaterThan(a), Set::GreaterThan(b))
        | (Set::EqualTo(a), Set::EqualTo(b)) => isapprox(a, b),
        _ => false,
    }
}

fn is_constraint_equal_kernel(left: &ConstraintObject, right: &ConstraintObject) -> bool {
    // JuMP drops structurally zero terms (e.g. `0 * dummy`); the sparse model does not store them.
    let nonzero = |c: &ConstraintObject| -> BTreeMap<usize, f64> {
        c.terms
            .iter()
            .filter(|(_, value)| **value != 0.0)
            .map(|(&k, &v)| (k, v))
            .collect()
    };
    let (left_terms, right_terms) = (nonzero(left), nonzero(right));
    if left_terms.keys().ne(right_terms.keys()) {
        eprintln!("terms differ: {left_terms:?} != {right_terms:?}");
        return false;
    }
    let mut result = true;
    for (key, value) in &left_terms {
        if !isapprox(*value, right_terms[key]) {
            eprintln!("{value} != {}", right_terms[key]);
            result = false;
        }
    }
    if !is_set_approx(left.set, right.set) {
        eprintln!("{:?} != {:?}", left.set, right.set);
        result = false;
    }
    result
}

fn is_constraint_equal(expected: &[ConstraintObject], observed: &[ConstraintObject]) -> bool {
    if expected.len() != observed.len() {
        eprintln!(
            "Vector lengths differ: expected {}, observed {}",
            expected.len(),
            observed.len()
        );
        return false;
    }
    for (i, (expected, observed)) in expected.iter().zip(observed).enumerate() {
        if !is_constraint_equal_kernel(expected, observed) {
            eprintln!(
                "Constraint {} differs\nLEFT {expected:?}\nRIGHT {observed:?}",
                i + 1
            );
            return false;
        }
    }
    true
}

/// `_create_table_for_tests(connection, table_name, table_rows, columns)`; `columns`
/// carry the DuckDB types that a Julia `DataFrame` of the given rows would get.
fn create_table_for_tests(
    connection: &Connection,
    table_name: &str,
    table_rows: &[String],
    columns: &[(&str, &str)],
) {
    let columns = columns
        .iter()
        .map(|(name, kind)| format!("{name} {kind}"))
        .collect::<Vec<_>>()
        .join(", ");
    connection
        .execute_batch(&format!(
            "CREATE OR REPLACE TABLE {table_name} ({columns});
             INSERT INTO {table_name} VALUES {};",
            table_rows.join(", ")
        ))
        .unwrap();
}

/// `_get_cons_object(model, name)` for the rows of one constraint family.
fn get_cons_object(model: &SparseModel, rows: &[usize]) -> Vec<ConstraintObject> {
    let mut terms = vec![BTreeMap::new(); model.constraints.len()];
    for column in 0..model.variables.len() {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            terms[model.row_indices[offset]].insert(column, model.values[offset]);
        }
    }
    rows.iter()
        .map(|&row| {
            let constraint = &model.constraints[row];
            let set = if constraint.lower == constraint.upper {
                Set::EqualTo(constraint.lower)
            } else if constraint.lower == f64::NEG_INFINITY {
                Set::LessThan(constraint.upper)
            } else if constraint.upper == f64::INFINITY {
                Set::GreaterThan(constraint.lower)
            } else {
                panic!("interval constraint {}", constraint.name)
            };
            ConstraintObject {
                terms: terms[row].clone(),
                set,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn test_tight_susd_constraints() {
    // Setup a temporary DuckDB connection and model
    let connection = Connection::open_in_memory().unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();

    // Create mock tables for testing
    // This first table is only necessary because we have a left join of var_flow with the asset table
    create_table_for_tests(
        &connection,
        "asset",
        &[
            "('input_1', 'aggregated', '3var-0', 'conversion', 15)".into(),
            "('input_2', 'compact_profiles', '3var-0', 'conversion', 15)".into(),
            "('death_star', 'aggregated', '3var-0', 'conversion', 15)".into(),
        ],
        &[
            ("asset", "VARCHAR"),
            ("vintage_method", "VARCHAR"),
            ("unit_commitment", "VARCHAR"),
            ("type", "VARCHAR"),
            ("technical_lifetime", "BIGINT"),
        ],
    );

    let variable_columns = [
        ("id", "BIGINT"),
        ("asset", "VARCHAR"),
        ("milestone_year", "BIGINT"),
        ("rep_period", "BIGINT"),
        ("time_block_start", "BIGINT"),
        ("time_block_end", "BIGINT"),
        ("unit_commitment_integer", "BOOLEAN"),
    ];
    create_table_for_tests(
        &connection,
        "var_units_on",
        &[
            "(1, 'input_1', 2050, 1, 1, 3, true)".into(),
            "(2, 'input_1', 2050, 1, 4, 7, true)".into(),
            "(3, 'input_2', 2050, 1, 1, 3, true)".into(),
            "(4, 'input_2', 2050, 1, 4, 7, true)".into(),
            "(5, 'death_star', 2050, 1, 1, 3, true)".into(),
            "(6, 'death_star', 2050, 1, 4, 7, true)".into(),
        ],
        &variable_columns,
    );
    let transition_rows: Vec<String> = vec![
        "(1, 'input_1', 2050, 1, 1, 2, true)".into(),
        "(2, 'input_1', 2050, 1, 4, 4, true)".into(),
        "(3, 'input_2', 2050, 1, 1, 2, true)".into(),
        "(4, 'input_2', 2050, 1, 4, 4, true)".into(),
        "(5, 'death_star', 2050, 1, 1, 2, true)".into(),
        "(6, 'death_star', 2050, 1, 4, 4, true)".into(),
    ];
    create_table_for_tests(
        &connection,
        "var_start_up",
        &transition_rows,
        &variable_columns,
    );
    create_table_for_tests(
        &connection,
        "var_shut_down",
        &transition_rows,
        &variable_columns,
    );

    let var_units_on = add_unit_commitment_variables(&connection, &mut model).unwrap();
    let (var_start_up, var_shut_down) =
        add_start_up_and_shut_down_variables(&connection, &mut model).unwrap();

    create_table_for_tests(
        &connection,
        "cons_unit_commitment_logic",
        &[
            "(1, 'input_1', 2050, 1, 1, 2)".into(),
            "(2, 'input_1', 2050, 1, 4, 4)".into(),
            "(3, 'input_2', 2050, 1, 1, 2)".into(),
            "(4, 'input_2', 2050, 1, 4, 4)".into(),
            "(5, 'death_star', 2050, 1, 1, 2)".into(),
            "(6, 'death_star', 2050, 1, 4, 4)".into(),
        ],
        &variable_columns[..6],
    );

    let rows = add_uc_logic_constraints(
        &connection,
        &mut model,
        &var_units_on,
        &var_start_up,
        &var_shut_down,
    )
    .unwrap();

    // Test the constraints
    let units_on = |i: usize| Expr::variable(var_units_on[i - 1]);
    let start_up = |i: usize| Expr::variable(var_start_up[i - 1]);
    let shut_down = |i: usize| Expr::variable(var_shut_down[i - 1]);

    let dummy = Expr::variable(
        model
            .add_variable(Variable {
                name: "dummy".into(),
                lower: f64::NEG_INFINITY,
                upper: f64::INFINITY,
                objective: 0.0,
                kind: VariableType::Continuous,
            })
            .unwrap(),
    );

    let expected_cons = [
        build_eq(0.0 * dummy.clone(), 0.0),
        build_eq(units_on(2) - units_on(1), start_up(2) - shut_down(2)),
        build_eq(0.0 * dummy.clone(), 0.0),
        build_eq(units_on(4) - units_on(3), start_up(4) - shut_down(4)),
        build_eq(0.0 * dummy, 0.0),
        build_eq(units_on(6) - units_on(5), start_up(6) - shut_down(6)),
    ];

    let model = model.build().unwrap();
    let observed_cons = get_cons_object(&model, &rows);

    assert!(is_constraint_equal(&expected_cons, &observed_cons));
}
