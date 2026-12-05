//! 1:1 port of upstream `test/test-constraint-limit-decommission-compact-method.jl`.
#![allow(dead_code)]

use std::collections::BTreeMap;

use duckdb::Connection;
use tulipa_energy_model::constraints::capacity::add_limit_decommission_compact_constraints;
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, MultiYearVariables,
};
use tulipa_energy_model::io::read_csv_folder;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, SparseModel, VariableId};
use tulipa_energy_model::variables::decommission::add_decommission_variables;
use tulipa_energy_model::variables::investments::add_investment_variables;

// --- Private ports of the test/utils.jl helpers used by this file ----------

#[derive(Clone, Debug)]
enum Value {
    Int(i64),
    Str(&'static str),
    Bool(bool),
    Float(f64),
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}
impl From<&'static str> for Value {
    fn from(value: &'static str) -> Self {
        Self::Str(value)
    }
}
impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}
impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

macro_rules! row {
    ($($value:expr),* $(,)?) => { vec![$(Value::from($value)),*] };
}

/// `_create_table_for_tests`: column types follow the DataFrame element types
/// (`Int` -> BIGINT, `String` -> VARCHAR, `Bool` -> BOOLEAN, `Float64` -> DOUBLE).
fn create_table_for_tests(
    connection: &Connection,
    table_name: &str,
    table_rows: &[Vec<Value>],
    columns: &[&str],
) {
    let types = table_rows[0].iter().map(|value| match value {
        Value::Int(_) => "BIGINT",
        Value::Str(_) => "VARCHAR",
        Value::Bool(_) => "BOOLEAN",
        Value::Float(_) => "DOUBLE",
    });
    let definition = columns
        .iter()
        .zip(types)
        .map(|(column, kind)| format!("\"{column}\" {kind}"))
        .collect::<Vec<_>>()
        .join(", ");
    let values = table_rows
        .iter()
        .map(|row| {
            let literals = row
                .iter()
                .map(|value| match value {
                    Value::Int(x) => x.to_string(),
                    Value::Str(x) => format!("'{}'", x.replace('\'', "''")),
                    Value::Bool(x) => x.to_string(),
                    Value::Float(x) if x.is_finite() => format!("{x:?}::DOUBLE"),
                    Value::Float(x) => format!("'{x}'::DOUBLE"),
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("({literals})")
        })
        .collect::<Vec<_>>()
        .join(", ");
    connection
        .execute_batch(&format!(
            "CREATE TABLE \"{table_name}\" ({definition}); INSERT INTO \"{table_name}\" VALUES {values};"
        ))
        .unwrap();
}

#[derive(Clone, Copy, Debug)]
enum Set {
    LessThan(f64),
    GreaterThan(f64),
    EqualTo(f64),
}

#[derive(Debug)]
struct ConstraintObject {
    terms: BTreeMap<usize, f64>,
    set: Set,
}

/// `JuMP.@build_constraint(sum(terms) + constant in sense(rhs))`.
fn build_constraint(
    terms: &[(VariableId, f64)],
    constant: f64,
    sense: fn(f64) -> Set,
    rhs: f64,
) -> ConstraintObject {
    let mut merged = BTreeMap::new();
    for &(variable, coefficient) in terms {
        *merged.entry(variable.0).or_insert(0.0) += coefficient;
    }
    merged.retain(|_, coefficient| *coefficient != 0.0);
    ConstraintObject {
        terms: merged,
        set: sense(rhs - constant),
    }
}

/// `_get_cons_object`: the constraint objects of the given model rows.
fn get_cons_object(model: &SparseModel, rows: &[usize]) -> Vec<ConstraintObject> {
    let mut terms = vec![BTreeMap::new(); model.constraints.len()];
    for column in 0..model.variables.len() {
        for k in model.column_starts[column]..model.column_starts[column + 1] {
            terms[model.row_indices[k]].insert(column, model.values[k]);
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
                panic!(
                    "interval constraint {} has no JuMP scalar set",
                    constraint.name
                )
            };
            ConstraintObject {
                terms: std::mem::take(&mut terms[row]),
                set,
            }
        })
        .collect()
}

fn isapprox(left: f64, right: f64) -> bool {
    left == right || (left - right).abs() <= f64::EPSILON.sqrt() * left.abs().max(right.abs())
}

fn is_set_approx(left: Set, right: Set) -> bool {
    match (left, right) {
        (Set::LessThan(l), Set::LessThan(r))
        | (Set::GreaterThan(l), Set::GreaterThan(r))
        | (Set::EqualTo(l), Set::EqualTo(r)) => isapprox(l, r),
        _ => false,
    }
}

fn is_constraint_equal_kernel(left: &ConstraintObject, right: &ConstraintObject) -> bool {
    if left.terms.keys().ne(right.terms.keys()) {
        eprintln!("constraint variables differ");
        return false;
    }
    let mut result = true;
    for (key, &coefficient) in &left.terms {
        if !isapprox(coefficient, right.terms[key]) {
            eprintln!("{coefficient} != {}", right.terms[key]);
            result = false;
        }
    }
    if !is_set_approx(left.set, right.set) {
        eprintln!("{:?} != {:?}", left.set, right.set);
        result = false;
    }
    result
}

/// `_is_constraint_equal` for vectors of constraints.
fn is_constraint_equal(expected: &[ConstraintObject], observed: &[ConstraintObject]) -> bool {
    if expected.len() != observed.len() {
        eprintln!(
            "Vector lengths differ: expected {}, observed {}",
            expected.len(),
            observed.len()
        );
        return false;
    }
    for (i, (left, right)) in expected.iter().zip(observed).enumerate() {
        if !is_constraint_equal_kernel(left, right) {
            eprintln!(
                "LEFT\n{left:?}\nRIGHT\n{right:?}\nConstraint {} differs",
                i + 1
            );
            return false;
        }
    }
    true
}

// --- Test items -------------------------------------------------------------

/// `_create_empty_table_for_tests` with Julia types mapped to DuckDB types
/// (`Int` -> BIGINT, `String` -> VARCHAR, `Bool` -> BOOLEAN, `Float64` -> DOUBLE).
fn create_empty_table_for_tests(
    connection: &Connection,
    table_name: &str,
    columns_with_types: &[(&str, &str)],
) {
    let definition = columns_with_types
        .iter()
        .map(|(column, kind)| format!("\"{column}\" {kind}"))
        .collect::<Vec<_>>()
        .join(", ");
    connection
        .execute_batch(&format!("CREATE TABLE \"{table_name}\" ({definition});"))
        .unwrap();
}

fn multi_year_fixture() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder(
        &connection,
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/Multi-year Investments"
        ),
    )
    .unwrap();
    connection
}

#[test]
fn test_add_limit_decommission_compact_method_constraints() {
    // Setup a temporary DuckDB connection and model
    let connection = multi_year_fixture();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();

    // Create variable tables
    create_table_for_tests(
        &connection,
        "var_assets_investment",
        &[
            row![1, "wind", 2030, true, 50, 0, f64::INFINITY],
            row![2, "wind", 2050, true, 50, 0, f64::INFINITY],
        ],
        &[
            "id",
            "asset",
            "milestone_year",
            "investment_integer",
            "capacity",
            "investment_min_limit",
            "investment_max_limit",
        ],
    );

    create_table_for_tests(
        &connection,
        "var_assets_decommission",
        &[
            row![1, "wind", 2030, 2020, true],
            row![2, "wind", 2050, 2030, true],
        ],
        &[
            "id",
            "asset",
            "milestone_year",
            "commission_year",
            "investment_integer",
        ],
    );

    create_empty_table_for_tests(
        &connection,
        "var_flows_investment",
        &[
            ("id", "BIGINT"),
            ("from_asset", "VARCHAR"),
            ("to_asset", "VARCHAR"),
            ("milestone_year", "BIGINT"),
            ("investment_integer", "BOOLEAN"),
            ("capacity", "DOUBLE"),
            ("investment_min_limit", "DOUBLE"),
            ("investment_max_limit", "DOUBLE"),
        ],
    );

    create_empty_table_for_tests(
        &connection,
        "var_flows_decommission",
        &[
            ("id", "BIGINT"),
            ("from_asset", "VARCHAR"),
            ("to_asset", "VARCHAR"),
            ("milestone_year", "BIGINT"),
            ("commission_year", "BIGINT"),
            ("investment_integer", "BOOLEAN"),
        ],
    );

    create_empty_table_for_tests(
        &connection,
        "var_assets_investment_energy",
        &[
            ("id", "BIGINT"),
            ("asset", "VARCHAR"),
            ("milestone_year", "BIGINT"),
        ],
    );

    create_empty_table_for_tests(
        &connection,
        "var_assets_decommission_energy",
        &[
            ("id", "BIGINT"),
            ("asset", "VARCHAR"),
            ("milestone_year", "BIGINT"),
            ("commission_year", "BIGINT"),
        ],
    );

    // Create model variables
    let investments = add_investment_variables(&connection, &mut model).unwrap();
    let decommissions = add_decommission_variables(&connection, &mut model).unwrap();
    let var_assets_investment = &investments.assets;
    let var_assets_decommission = &decommissions.assets;

    // Create expressions
    let expressions = create_multi_year_expressions(
        &connection,
        &MultiYearVariables {
            assets_investment: &investments.assets,
            assets_decommission: &decommissions.assets,
            assets_investment_energy: &investments.assets_energy,
            assets_decommission_energy: &decommissions.assets_energy,
            flows_investment: &investments.flows,
            flows_decommission: &decommissions.flows,
        },
    )
    .unwrap();
    let expr_avail_compact_method = &expressions.assets_compact;

    // Create constraint tables
    create_table_for_tests(
        &connection,
        "cons_limit_decommission_compact_vintage_method",
        &[row![1, "wind", 2030, 2020], row![2, "wind", 2050, 2030]],
        &["id", "asset", "milestone_year", "commission_year"],
    );

    // Create model constraints
    let rows = add_limit_decommission_compact_constraints(
        &connection,
        &mut model,
        expr_avail_compact_method,
    )
    .unwrap();
    let model = model.build().unwrap();

    let expected_cons = [
        // 0.07 - var_assets_decommission[1] >= 0
        build_constraint(
            &[(var_assets_decommission[0], -1.0)],
            0.07,
            Set::GreaterThan,
            0.0,
        ),
        // 0.02 + var_assets_investment[1] - var_assets_decommission[2] >= 0
        build_constraint(
            &[
                (var_assets_investment[0], 1.0),
                (var_assets_decommission[1], -1.0),
            ],
            0.02,
            Set::GreaterThan,
            0.0,
        ),
    ];
    let observed_cons = get_cons_object(&model, &rows);
    assert!(is_constraint_equal(&expected_cons, &observed_cons));
}
