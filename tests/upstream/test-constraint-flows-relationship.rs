//! 1:1 port of upstream `test/test-constraint-flows-relationship.jl`.
#![allow(dead_code)]

use std::collections::BTreeMap;

use duckdb::Connection;
use tulipa_energy_model::constraints::flows_relationships::add_flows_relationships_constraints;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, SparseModel, VariableId};
use tulipa_energy_model::variables::flows::add_flow_variables;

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
fn test_add_flows_relationships_constraints() {
    // Setup a temporary DuckDB connection and model
    let connection = Connection::open_in_memory().unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();

    // Create mock tables for testing using register_data_frame
    create_table_for_tests(
        &connection,
        "asset",
        &[
            row!["input_1", "none"],
            row!["input_2", "none"],
            row!["death_star", "none"],
        ],
        &["asset", "vintage_method"],
    );

    create_table_for_tests(
        &connection,
        "flow",
        &[
            row!["input_1", "death_star", false],
            row!["input_2", "death_star", false],
            row!["death_star", "output_1", false],
            row!["death_star", "output_2", false],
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
            row![5, "death_star", "output_1", 2025, 1, 1, 3],
            row![6, "death_star", "output_1", 2025, 1, 4, 5],
            row![7, "death_star", "output_2", 2025, 1, 1, 4],
            row![8, "death_star", "output_2", 2025, 1, 5, 5],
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
        "cons_flows_relationships",
        &[
            row![
                1,
                "death_star_output_1_death_star_output_2",
                2025,
                1,
                1,
                4,
                "death_star",
                "output_1",
                "death_star",
                "output_2",
                "==",
                0.0,
                1.0,
            ],
            row![
                2,
                "death_star_output_1_death_star_output_2",
                2025,
                1,
                5,
                5,
                "death_star",
                "output_1",
                "death_star",
                "output_2",
                "==",
                0.0,
                1.0,
            ],
            row![
                3,
                "death_star_output_1_input_1_death_star",
                2025,
                1,
                1,
                3,
                "death_star",
                "output_1",
                "input_1",
                "death_star",
                ">=",
                1.0,
                10.0,
            ],
            row![
                4,
                "death_star_output_1_input_1_death_star",
                2025,
                1,
                4,
                5,
                "death_star",
                "output_1",
                "input_1",
                "death_star",
                ">=",
                1.0,
                10.0,
            ],
            row![
                5,
                "input_1_death_star_death_star_output_1",
                2025,
                1,
                1,
                3,
                "input_1",
                "death_star",
                "death_star",
                "output_1",
                "<=",
                -1.0,
                -1.0,
            ],
            row![
                6,
                "input_1_death_star_death_star_output_1",
                2025,
                1,
                4,
                5,
                "input_1",
                "death_star",
                "death_star",
                "output_1",
                "<=",
                -1.0,
                -1.0,
            ],
            row![
                7,
                "input_1_death_star_input_2_death_star",
                2025,
                1,
                1,
                2,
                "input_1",
                "death_star",
                "input_2",
                "death_star",
                "==",
                0.0,
                1.0,
            ],
            row![
                8,
                "input_1_death_star_input_2_death_star",
                2025,
                1,
                3,
                5,
                "input_1",
                "death_star",
                "input_2",
                "death_star",
                "==",
                0.0,
                1.0,
            ],
        ],
        &[
            "id",
            "asset",
            "milestone_year",
            "rep_period",
            "time_block_start",
            "time_block_end",
            "flow_1_from_asset",
            "flow_1_to_asset",
            "flow_2_from_asset",
            "flow_2_to_asset",
            "sense",
            "constant",
            "ratio",
        ],
    );

    let var_flow = add_flow_variables(&connection, &mut model).unwrap();

    let rows = add_flows_relationships_constraints(&connection, &mut model, &var_flow).unwrap();
    let model = model.build().unwrap();

    // components of the expected constraints
    let expected_coefficients: [&[f64]; 8] = [
        &[3.0, 1.0, -4.0],
        &[1.0, -1.0],
        &[-10.0, -20.0, 3.0],
        &[-20.0, 2.0],
        &[1.0, 2.0, 3.0],
        &[2.0, 2.0],
        &[1.0, 1.0, -2.0],
        &[3.0, -3.0],
    ];
    let expected_flows_ids: [&[usize]; 8] = [
        &[5, 6, 7],
        &[6, 8],
        &[1, 2, 5],
        &[2, 6],
        &[1, 2, 5],
        &[2, 6],
        &[1, 2, 3],
        &[2, 4],
    ];
    let expected_senses: [fn(f64) -> Set; 8] = [
        Set::EqualTo,
        Set::EqualTo,
        Set::GreaterThan,
        Set::GreaterThan,
        Set::LessThan,
        Set::LessThan,
        Set::EqualTo,
        Set::EqualTo,
    ];
    let expected_rhs = [0.0, 0.0, 1.0, 1.0, -1.0, -1.0, 0.0, 0.0];

    // test the constraints
    let expected_cons: Vec<_> = (0..8)
        .map(|i| {
            let terms: Vec<_> = expected_flows_ids[i]
                .iter()
                .zip(expected_coefficients[i])
                .map(|(&id, &e_coef)| (var_flow[id - 1], e_coef))
                .collect();
            // sum(e_coef * var_flow[id]) - e_rhs in e_sense(0.0)
            build_constraint(&terms, -expected_rhs[i], expected_senses[i], 0.0)
        })
        .collect();
    let observed_cons = get_cons_object(&model, &rows);
    assert!(is_constraint_equal(&expected_cons, &observed_cons));
}
