//! Port of upstream `test/utils.jl` (the `CommonSetup` snippet and the
//! `TestData` module), restricted to the helpers used by the ported files
//! registered in `tests/upstream-port-g1.rs`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use duckdb::Connection;
use tulipa_energy_model::input_schemas::{schema, schema_per_table_name};
use tulipa_energy_model::matrix::{SparseModel, VariableId, VariableType};
use tulipa_energy_model::structures::CompiledModel;

/// `INPUT_FOLDER`: upstream `test/inputs`, copied to `tests/fixtures`.
pub fn input_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

/// Upstream checkout used by tests that need files the Rust repository did
/// not copy (benchmark data and documentation tutorials).
pub fn upstream_folder() -> PathBuf {
    PathBuf::from(
        std::env::var("TULIPA_UPSTREAM_DIR")
            .expect("set TULIPA_UPSTREAM_DIR to a TulipaEnergyModel.jl checkout (commit c5c1b11b)"),
    )
}

/// `_read_csv_folder`: reads the CSV files using the model schema.
pub fn read_csv_folder(connection: &Connection, input_dir: impl AsRef<Path>) {
    tulipa_energy_model::io::read_csv_folder(connection, input_dir).unwrap();
}

/// `TulipaIO.read_csv_folder` without schemas (types are inferred).
pub fn tulipa_io_read_csv_folder(connection: &Connection, input_dir: impl AsRef<Path>) {
    tulipa_energy_model::io::read_csv_folder_inferred(connection, input_dir).unwrap();
}

/// `DBInterface.connect(DuckDB.DB)`.
pub fn connect() -> Connection {
    Connection::open_in_memory().unwrap()
}

/// `_create_connection_from_dict`: every entry is `(table_name, SELECT ...)`.
pub fn create_connection_from_dict(data: &[(&str, String)]) -> Connection {
    let connection = connect();
    let schemas = schema_per_table_name(&schema().unwrap()).unwrap();
    for (table_name, select) in data {
        if !schemas.contains_key(*table_name) {
            panic!("Table '{table_name}' does not exist");
        }
        connection
            .execute_batch(&format!("CREATE TABLE {table_name} AS {select}"))
            .unwrap();
    }
    connection
}

/// `TestData.simplest_data`. Julia `Int` columns become `BIGINT`, `Int32`
/// becomes `INTEGER` and `String` becomes `VARCHAR`, as in a registered
/// DataFrame.
pub fn simplest_data() -> Vec<(&'static str, String)> {
    let s = |sql: &str| sql.to_owned();
    vec![
        (
            "asset",
            s("SELECT * FROM (VALUES ('some_producer', 'producer'), ('some_consumer', 'consumer')) t(asset, type)"),
        ),
        (
            "asset_both",
            s("SELECT asset, 2030::BIGINT AS commission_year, 2030::BIGINT AS milestone_year FROM (VALUES ('some_producer'), ('some_consumer')) t(asset)"),
        ),
        (
            "asset_commission",
            s("SELECT asset, 2030::BIGINT AS commission_year FROM (VALUES ('some_producer'), ('some_consumer')) t(asset)"),
        ),
        (
            "asset_milestone",
            s("SELECT asset, 2030::BIGINT AS milestone_year FROM (VALUES ('some_producer'), ('some_consumer')) t(asset)"),
        ),
        (
            "flow",
            s("SELECT 'some_producer' AS from_asset, 'some_consumer' AS to_asset"),
        ),
        (
            "flow_both",
            s("SELECT NULL::VARCHAR AS from_asset, NULL::VARCHAR AS to_asset, NULL::BIGINT AS commission_year, NULL::BIGINT AS milestone_year WHERE false"),
        ),
        (
            "flow_commission",
            s("SELECT 'some_producer' AS from_asset, 'some_consumer' AS to_asset, 2030::BIGINT AS commission_year"),
        ),
        (
            "flow_milestone",
            s("SELECT 'some_producer' AS from_asset, 'some_consumer' AS to_asset, 2030::BIGINT AS milestone_year"),
        ),
        (
            "rep_periods_data",
            s("SELECT 2030::BIGINT AS milestone_year, rep_period::BIGINT AS rep_period FROM (VALUES (1), (2)) t(rep_period)"),
        ),
        (
            "timeframe_data",
            s("SELECT 2030::BIGINT AS milestone_year, period::BIGINT AS period FROM range(1, 366) r(period)"),
        ),
        (
            "rep_periods_mapping",
            s("SELECT 2030::BIGINT AS milestone_year, 1::INTEGER AS scenario, period::BIGINT AS period, ((period - 1) % 2 + 1)::BIGINT AS rep_period FROM range(1, 366) r(period)"),
        ),
    ]
}

/// Julia's `isapprox(a, b; atol, rtol)`.
pub fn isapprox(a: f64, b: f64, atol: f64, rtol: f64) -> bool {
    a == b || (a - b).abs() <= atol.max(rtol * a.abs().max(b.abs()))
}

/// `@test a ≈ b atol = ...` / `rtol = ...`. As in Julia, giving only `atol`
/// means `rtol = 0`.
#[macro_export]
macro_rules! assert_approx {
    ($a:expr, $b:expr, atol = $atol:expr) => {
        $crate::assert_approx!(@check $a, $b, $atol, 0.0)
    };
    ($a:expr, $b:expr, rtol = $rtol:expr) => {
        $crate::assert_approx!(@check $a, $b, 0.0, $rtol)
    };
    (@check $a:expr, $b:expr, $atol:expr, $rtol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!(
            $crate::utils::isapprox(a, b, $atol, $rtol),
            "{a} is not approximately {b} (atol = {}, rtol = {})",
            $atol,
            $rtol
        );
    }};
}

/// Constraint set, as in MathOptInterface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Set {
    LessThan(f64),
    EqualTo(f64),
    GreaterThan(f64),
    Interval(f64, f64),
}

/// `JuMP.constraint_object` of a scalar affine constraint. Zero coefficients
/// are not stored, as in the sparse model.
#[derive(Clone, Debug)]
pub struct ScalarConstraint {
    pub terms: BTreeMap<usize, f64>,
    pub set: Set,
    pub names: BTreeMap<usize, String>,
}

/// `JuMP.@build_constraint(sum(terms) <sense> 0)` with constant moved to the set.
pub fn build_constraint(terms: &[(VariableId, f64)], set: Set) -> ScalarConstraint {
    let mut map = BTreeMap::new();
    for &(variable, coefficient) in terms {
        *map.entry(variable.0).or_insert(0.0) += coefficient;
    }
    map.retain(|_, coefficient| *coefficient != 0.0);
    ScalarConstraint {
        terms: map,
        set,
        names: BTreeMap::new(),
    }
}

fn set_from_bounds(lower: f64, upper: f64) -> Set {
    if lower == upper {
        Set::EqualTo(lower)
    } else if lower == f64::NEG_INFINITY {
        Set::LessThan(upper)
    } else if upper == f64::INFINITY {
        Set::GreaterThan(lower)
    } else {
        Set::Interval(lower, upper)
    }
}

/// Coefficients of every row of a column-compressed model.
pub fn row_terms(model: &SparseModel) -> Vec<BTreeMap<usize, f64>> {
    let mut rows = vec![BTreeMap::new(); model.constraints.len()];
    for column in 0..model.variables.len() {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            rows[model.row_indices[offset]].insert(column, model.values[offset]);
        }
    }
    rows
}

/// `_get_cons_object(model, name)`: the constraints attached to `name`, in
/// the order of the `cons_<table>` index table.
pub fn get_cons_object(compiled: &CompiledModel, name: &str) -> Vec<ScalarConstraint> {
    let attachment = compiled
        .constraint_attachments
        .iter()
        .find(|attachment| attachment.name == name)
        .unwrap_or_else(|| panic!("no constraint named {name}"));
    let terms = row_terms(&compiled.model);
    attachment
        .rows
        .iter()
        .map(|&row| {
            let constraint = &compiled.model.constraints[row];
            let names = terms[row]
                .keys()
                .map(|&column| (column, compiled.model.variables[column].name.clone()))
                .collect();
            ScalarConstraint {
                terms: terms[row].clone(),
                set: set_from_bounds(constraint.lower, constraint.upper),
                names,
            }
        })
        .collect()
}

fn signed_string(x: f64) -> String {
    format!("{} {}", if x >= 0.0 { "+" } else { "-" }, x.abs())
}

/// `_show_constraint`.
pub fn show_constraint(constraint: &ScalarConstraint) {
    for (variable, coefficient) in &constraint.terms {
        let name = constraint
            .names
            .get(variable)
            .cloned()
            .unwrap_or_else(|| format!("x{variable}"));
        println!("{} {name}", signed_string(*coefficient));
    }
    println!("{:?}", constraint.set);
    println!();
}

fn is_set_approx(s1: Set, s2: Set) -> bool {
    let approx = |a: f64, b: f64| isapprox(a, b, 0.0, f64::EPSILON.sqrt());
    match (s1, s2) {
        (Set::LessThan(a), Set::LessThan(b))
        | (Set::EqualTo(a), Set::EqualTo(b))
        | (Set::GreaterThan(a), Set::GreaterThan(b)) => approx(a, b),
        (Set::Interval(a, b), Set::Interval(c, d)) => approx(a, c) && approx(b, d),
        _ => false,
    }
}

/// `_is_constraint_equal_kernel`.
pub fn is_constraint_equal_kernel(left: &ScalarConstraint, right: &ScalarConstraint) -> bool {
    let missing_in_right: Vec<_> = left
        .terms
        .keys()
        .filter(|key| !right.terms.contains_key(key))
        .collect();
    if !missing_in_right.is_empty() {
        eprintln!("missing in right constraint: {missing_in_right:?}");
        return false;
    }
    let missing_in_left: Vec<_> = right
        .terms
        .keys()
        .filter(|key| !left.terms.contains_key(key))
        .collect();
    if !missing_in_left.is_empty() {
        eprintln!("missing in left constraint: {missing_in_left:?}");
        return false;
    }
    let mut result = true;
    for (key, &value) in &left.terms {
        if !isapprox(value, right.terms[key], 0.0, f64::EPSILON.sqrt()) {
            eprintln!("{value} != {}", right.terms[key]);
            result = false;
        }
    }
    if !is_set_approx(left.set, right.set) {
        eprintln!("{:?} != {:?}", left.set, right.set);
        result = false;
    }
    result
}

/// `_is_constraint_equal`.
pub fn is_constraint_equal(left: &ScalarConstraint, right: &ScalarConstraint) -> bool {
    if !is_constraint_equal_kernel(left, right) {
        println!("LEFT");
        show_constraint(left);
        println!("RIGHT");
        show_constraint(right);
        false
    } else {
        true
    }
}

/// Variables of the `var_<name>` table, indexed by the table's 1-based `id`.
pub fn variable_container<'a>(compiled: &'a CompiledModel, table_name: &str) -> &'a [VariableId] {
    &compiled
        .variable_tables
        .iter()
        .find(|table| table.table_name == table_name)
        .unwrap_or_else(|| panic!("no variable table {table_name}"))
        .variables
}

/// The parts of upstream's `Base.show(io, ::EnergyProblem)` that describe a
/// created model (`JuMP.num_variables` and `JuMP.num_constraints`). A bound
/// constraint is a finite lower (`GreaterThan`) or upper (`LessThan`) bound,
/// plus `Integer` for integer variables. Upstream sets bounds with
/// `set_lower_bound`/`set_upper_bound`, so equal finite bounds still count as
/// two constraints (a `JuMP.fix`ed variable would count as one `EqualTo`, but
/// the sparse model cannot tell those apart).
pub fn model_info_lines(model: &SparseModel) -> Vec<String> {
    let bounds: usize = model
        .variables
        .iter()
        .map(|variable| {
            usize::from(variable.lower.is_finite())
                + usize::from(variable.upper.is_finite())
                + usize::from(variable.kind == VariableType::Integer)
        })
        .sum();
    vec![
        format!("    - Number of variables: {}", model.variables.len()),
        format!("    - Number of constraints for variable bounds: {bounds}"),
        format!(
            "    - Number of structural constraints: {}",
            model.constraints.len()
        ),
    ]
}

/// `split(read(path, String))` for a file in upstream `test/io-outputs`,
/// stored in the Rust repository under `tests/upstream/io-outputs`.
pub fn read_io_output_tokens(file: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("upstream")
        .join("io-outputs")
        .join(file);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

#[cfg(feature = "highs-solver")]
pub mod highs {
    use duckdb::Connection;
    use toml::{Table, Value};
    use tulipa_energy_model::run_scenario::{run_scenario, ScenarioResult};
    use tulipa_energy_model::solve_model::{highs::HighsSolver, TerminationStatus};

    /// `HiGHS.Optimizer` with `default_parameters(HiGHS.Optimizer)` merged
    /// with `parameters`; with explicit parameters, upstream replaces the
    /// defaults, so pass `output_flag` explicitly in that case.
    pub fn solver(parameters: &[(&str, Value)]) -> HighsSolver {
        let parameters = if parameters.is_empty() {
            tulipa_energy_model::default_parameters("HiGHS")
        } else {
            parameters
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect::<Table>()
        };
        HighsSolver { parameters }
    }

    /// `TulipaEnergyModel.run_scenario(connection; optimizer_parameters, show_log = :none)`.
    pub fn run_scenario_with(
        connection: &Connection,
        parameters: &[(&str, Value)],
    ) -> ScenarioResult {
        run_scenario(connection, &solver(parameters), None, true).unwrap()
    }

    /// `TulipaEnergyModel.run_scenario(connection; show_log = :none)`.
    pub fn run_default_scenario(connection: &Connection) -> ScenarioResult {
        run_scenario_with(connection, &[])
    }

    /// `energy_problem.objective_value`.
    pub fn objective_value(result: &ScenarioResult) -> f64 {
        result
            .result
            .solution
            .as_ref()
            .map_or(f64::NAN, |s| s.objective)
    }

    /// `JuMP.is_solved_and_feasible(energy_problem.model)` / `energy_problem.solved`.
    pub fn is_solved_and_feasible(result: &ScenarioResult) -> bool {
        result.result.status == TerminationStatus::Optimal && result.result.solution.is_some()
    }
}
