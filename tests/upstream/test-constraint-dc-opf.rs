//! 1:1 port of upstream `test/test-constraint-dc-opf.jl`.
#![allow(dead_code)]

use std::collections::BTreeMap;

use duckdb::Connection;
use tulipa_energy_model::constraints::power_flow::add_dc_power_flow_constraints;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, SparseModel, VariableId};
use tulipa_energy_model::variables::flows::add_flow_variables;
use tulipa_energy_model::variables::power_flow::add_power_flow_variables;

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

#[test]
fn test_add_dc_power_flow_constraints() {
    // Setup a temporary DuckDB connection and model
    let connection = Connection::open_in_memory().unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();

    // Create mock tables for testing using register_data_frame
    // This first table is only necessary because we have a left join of var_flow with the asset
    create_table_for_tests(
        &connection,
        "asset",
        &[row!["input_1", "none"], row!["input_2", "none"]],
        &["asset", "vintage_method"],
    );

    create_table_for_tests(
        &connection,
        "flow",
        &[
            row!["input_1", "death_star", true],
            row!["input_2", "death_star", true],
        ],
        &["from_asset", "to_asset", "is_transport"],
    );

    create_table_for_tests(
        &connection,
        "var_flow",
        &[
            row![1, "input_1", "death_star", 2025, 1, 1, 1],
            row![2, "input_1", "death_star", 2025, 1, 2, 5],
            row![3, "input_2", "death_star", 2025, 1, 1, 2],
            row![4, "input_2", "death_star", 2025, 1, 3, 5],
        ],
        &[
            "id",
            "from_asset",
            "to_asset",
            "milestone_year",
            "rep_period",
            "time_block_start",
            "time_block_end",
        ],
    );

    create_table_for_tests(
        &connection,
        "var_electricity_angle",
        &[
            row![1, "input_1", 2025, 1, 1, 3],
            row![2, "input_1", 2025, 1, 4, 5],
            row![3, "death_star", 2025, 1, 1, 5],
        ],
        &[
            "id",
            "asset",
            "milestone_year",
            "rep_period",
            "time_block_start",
            "time_block_end",
        ],
    );

    create_table_for_tests(
        &connection,
        "cons_dc_power_flow",
        &[
            row![1, "input_1", "death_star", 2025, 1, 1, 1],
            row![2, "input_1", "death_star", 2025, 1, 2, 3],
            row![3, "input_1", "death_star", 2025, 1, 4, 5],
        ],
        &[
            "id",
            "from_asset",
            "to_asset",
            "milestone_year",
            "rep_period",
            "time_block_start",
            "time_block_end",
        ],
    );

    let var_flow = add_flow_variables(&connection, &mut model).unwrap();
    let var_electricity_angle = add_power_flow_variables(&connection, &mut model).unwrap();

    create_table_for_tests(
        &connection,
        "flow_milestone",
        &[
            row!["input_1", "death_star", 2025, true, 0.5],
            row!["input_2", "death_star", 2025, false, 0.4],
        ],
        &[
            "from_asset",
            "to_asset",
            "milestone_year",
            "dc_opf",
            "reactance",
        ],
    );

    create_table_for_tests(
        &connection,
        "rep_periods_data",
        &[row![2025, 1]],
        &["milestone_year", "rep_period"],
    );

    create_table_for_tests(
        &connection,
        "model_parameters",
        &[row![100.0]],
        &["power_system_base"],
    );

    let rows =
        add_dc_power_flow_constraints(&connection, &mut model, &var_flow, &var_electricity_angle)
            .unwrap();
    let model = model.build().unwrap();

    // components of the expected constraints
    let expected_ids = [(1, 1, 3), (2, 1, 3), (2, 2, 3)];

    // parameters for the expected constraints
    let power_system_base = 100.0;
    let reactance = 0.5;

    // test the constraints
    let expected_cons: Vec<_> = expected_ids
        .iter()
        .map(|&(flow_id, from_asset_id, to_asset_id)| {
            build_constraint(
                &[
                    (var_flow[flow_id - 1], reactance),
                    (var_electricity_angle[from_asset_id - 1], -power_system_base),
                    (var_electricity_angle[to_asset_id - 1], power_system_base),
                ],
                0.0,
                Set::EqualTo,
                0.0,
            )
        })
        .collect();
    let observed_cons = get_cons_object(&model, &rows);
    assert!(is_constraint_equal(&expected_cons, &observed_cons));
}
