//! Port of upstream `test/test-constraints-minimum-up-down-time.jl`.
//!
//! JuMP constraint objects are compared through the compiled sparse rows: the
//! expected constraints are built like `JuMP.@build_constraint` (all terms on
//! the left-hand side, the constant moved to the set) and compared with the
//! rows attached to the upstream constraint name.

use std::collections::BTreeMap;
use std::ops::{Add, Mul, Sub};

use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};
use tulipa_energy_model::data_preparation::populate_with_defaults;
use tulipa_energy_model::io::read_csv_folder;
use tulipa_energy_model::matrix::VariableId;

// ---------------------------------------------------------------------------
// Private ports of the CommonSetup helpers (test/utils.jl)
// ---------------------------------------------------------------------------

const INPUT_FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn read_csv_folder_into(connection: &Connection, input_dir: &str) {
    read_csv_folder(connection, format!("{INPUT_FOLDER}/{input_dir}")).unwrap();
}

/// Affine expression in the compiled model's columns (a `JuMP.AffExpr`).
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

impl Sub<Expr> for f64 {
    type Output = Expr;
    fn sub(self, rhs: Expr) -> Expr {
        Expr::from(self) - rhs
    }
}

fn sum(expressions: impl IntoIterator<Item = Expr>) -> Expr {
    expressions
        .into_iter()
        .fold(Expr::default(), |total, expression| total + expression)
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

fn build_constraint(lhs: Expr, rhs: Expr, set: fn(f64) -> Set) -> ConstraintObject {
    let function = lhs - rhs;
    ConstraintObject {
        terms: function.terms,
        set: set(-function.constant),
    }
}

/// `JuMP.@build_constraint(lhs <= rhs)`
fn build_le(lhs: Expr, rhs: impl Into<Expr>) -> ConstraintObject {
    build_constraint(lhs, rhs.into(), Set::LessThan)
}

/// `JuMP.@build_constraint(lhs == rhs)`
fn build_eq(lhs: Expr, rhs: impl Into<Expr>) -> ConstraintObject {
    build_constraint(lhs, rhs.into(), Set::EqualTo)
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
    // JuMP drops structurally zero terms; the sparse model does not store them.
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

fn is_constraint_equal(left: &ConstraintObject, right: &ConstraintObject) -> bool {
    if is_constraint_equal_kernel(left, right) {
        true
    } else {
        eprintln!("LEFT {left:?}\nRIGHT {right:?}");
        false
    }
}

fn is_constraint_equal_vec(expected: &[ConstraintObject], observed: &[ConstraintObject]) -> bool {
    if expected.len() != observed.len() {
        eprintln!(
            "Vector lengths differ: expected {}, observed {}",
            expected.len(),
            observed.len()
        );
        return false;
    }
    for (i, (expected, observed)) in expected.iter().zip(observed).enumerate() {
        if !is_constraint_equal(expected, observed) {
            eprintln!("Constraint {} differs", i + 1);
            return false;
        }
    }
    true
}

/// The compiled counterpart of upstream's `EnergyProblem` after `create_model!`.
struct EnergyProblem {
    connection: Connection,
    compiled: CompiledModel,
    rows: Vec<BTreeMap<usize, f64>>,
}

impl EnergyProblem {
    fn new(connection: Connection) -> Self {
        let compiled = compile_model_with_metadata(&connection).unwrap();
        let model = &compiled.model;
        let mut rows = vec![BTreeMap::new(); model.constraints.len()];
        for column in 0..model.variables.len() {
            for offset in model.column_starts[column]..model.column_starts[column + 1] {
                rows[model.row_indices[offset]].insert(column, model.values[offset]);
            }
        }
        Self {
            connection,
            compiled,
            rows,
        }
    }

    fn variable_ids(&self, key: &str) -> &[VariableId] {
        let table_name = format!("var_{key}");
        &self
            .compiled
            .variable_tables
            .iter()
            .find(|table| table.table_name == table_name)
            .unwrap_or_else(|| panic!("no variable table {table_name}"))
            .variables
    }

    /// `energy_problem.variables[key].container[id]`
    fn variable(&self, key: &str, id: i64) -> Expr {
        Expr::variable(self.variable_ids(key)[usize::try_from(id - 1).unwrap()])
    }

    fn constraint_rows(&self, name: &str) -> &[usize] {
        &self
            .compiled
            .constraint_attachments
            .iter()
            .find(|attachment| attachment.name == name)
            .unwrap_or_else(|| panic!("no constraint {name}"))
            .rows
    }

    fn constraint_object(&self, row: usize) -> ConstraintObject {
        let constraint = &self.compiled.model.constraints[row];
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
            terms: self.rows[row].clone(),
            set,
        }
    }

    /// `_get_cons_object(model, name)`
    fn get_cons_object(&self, name: &str) -> Vec<ConstraintObject> {
        self.constraint_rows(name)
            .iter()
            .map(|&row| self.constraint_object(row))
            .collect()
    }

    /// `JuMP.constraint_object(model[name][id])`
    fn model_constraint(&self, name: &str, id: i64) -> ConstraintObject {
        self.constraint_object(self.constraint_rows(name)[usize::try_from(id - 1).unwrap()])
    }

    /// `energy_problem.constraints[key].num_rows`
    fn num_rows(&self, key: &str) -> usize {
        self.connection
            .query_row(&format!("SELECT count(*) FROM cons_{key}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// `JuMP.num_constraints(model; count_variable_in_set_constraints = false)`
    fn num_constraints(&self) -> usize {
        self.compiled.model.constraints.len()
    }

    /// `energy_problem.expressions[:available_asset_units_aggregated_vintage_method].expressions[:assets][id]`
    ///
    /// Rebuilt from the `expr_*` table written during model creation (the same data the
    /// expression was attached from), without re-running the table creation.
    fn available_asset_units_aggregated_vintage_method(&self, id: i64) -> Expr {
        let (initial_units, investments, decommissions): (f64, String, String) = self
            .connection
            .query_row(
                "SELECT initial_units,
                     COALESCE(list_sort(var_investment_indices), [])::VARCHAR,
                     COALESCE(list_sort(var_decommission_indices), [])::VARCHAR
                 FROM expr_available_asset_units_aggregated_vintage_method WHERE id = ?",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        let parse = |list: &str| -> Vec<i64> {
            list.trim_matches(|c| c == '[' || c == ']')
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(|item| item.parse().unwrap())
                .collect()
        };
        let mut expression = Expr::from(initial_units);
        for index in parse(&investments) {
            expression = expression + self.variable("assets_investment", index);
        }
        for index in parse(&decommissions) {
            expression = expression - self.variable("assets_decommission", index);
        }
        expression
    }
}

// ---------------------------------------------------------------------------
// Port of the ConsMinUpDownTimeSetup snippet
// ---------------------------------------------------------------------------

/// Keyword arguments of `create_minimum_up_down_time_problem`.
struct MinUpDownTimeOptions {
    partitioned: bool,
    minimum_up_time: i32,
    minimum_down_time: i32,
    maximum_up_time: Option<i32>,
}

impl Default for MinUpDownTimeOptions {
    fn default() -> Self {
        Self {
            partitioned: false,
            minimum_up_time: 4,
            minimum_down_time: 4,
            maximum_up_time: None,
        }
    }
}

/// Builds the same input tables as the upstream TulipaBuilder/TulipaClustering
/// (`dummy_cluster!`) setup, then creates the model.
fn create_minimum_up_down_time_problem(
    resolution: f64,
    options: MinUpDownTimeOptions,
) -> EnergyProblem {
    let MinUpDownTimeOptions {
        partitioned,
        minimum_up_time,
        minimum_down_time,
        maximum_up_time,
    } = options;
    let connection = Connection::open_in_memory().unwrap();
    let num_timesteps = if partitioned { 7 } else { 9 };
    // The maximum up time is optional, so it is only added when it is given.
    let (max_column, max_value) = match maximum_up_time {
        Some(value) => (", maximum_up_time INTEGER".to_owned(), format!(", {value}")),
        None => (String::new(), String::new()),
    };
    let mut sql = format!(
        "CREATE TABLE asset (asset VARCHAR, type VARCHAR, vintage_method VARCHAR,
             unit_commitment VARCHAR, unit_commitment_integer BOOLEAN,
             minimum_up_time INTEGER, minimum_down_time INTEGER{max_column});
         CREATE TABLE asset_both (asset VARCHAR, commission_year INTEGER,
             milestone_year INTEGER, initial_units DOUBLE);
         CREATE TABLE assets_profiles (asset VARCHAR, commission_year INTEGER,
             profile_name VARCHAR, profile_type VARCHAR);
         CREATE TABLE flow (from_asset VARCHAR, to_asset VARCHAR);
         CREATE TABLE flow_both (from_asset VARCHAR, to_asset VARCHAR,
             commission_year INTEGER, milestone_year INTEGER);
         CREATE TABLE profiles_rep_periods (milestone_year INTEGER, rep_period INTEGER,
             profile_name VARCHAR, timestep INTEGER, value DOUBLE);
         CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER,
             num_timesteps INTEGER, resolution DOUBLE);
         INSERT INTO rep_periods_data VALUES (2050, 1, {num_timesteps}, 1.0);
         CREATE TABLE rep_periods_mapping (milestone_year INTEGER, period INTEGER,
             rep_period INTEGER, weight DOUBLE);
         INSERT INTO rep_periods_mapping VALUES (2050, 1, 1, 1.0);
         CREATE TABLE timeframe_data (milestone_year INTEGER, period INTEGER,
             num_timesteps INTEGER);
         INSERT INTO timeframe_data VALUES (2050, 1, {num_timesteps});"
    );
    if partitioned {
        let max_default = if maximum_up_time.is_some() {
            ", NULL"
        } else {
            ""
        };
        sql += &format!(
            "INSERT INTO asset VALUES ('sink', 'consumer', 'aggregated', 'none', false, 1, 1{max_default});
             INSERT INTO asset_both VALUES ('sink', 2050, 2050, 0.0);
             CREATE TABLE assets_rep_periods_partitions (asset VARCHAR, milestone_year INTEGER,
                 rep_period INTEGER, specification VARCHAR, partition VARCHAR);
             CREATE TABLE flows_rep_periods_partitions (from_asset VARCHAR, to_asset VARCHAR,
                 milestone_year INTEGER, rep_period INTEGER, specification VARCHAR,
                 partition VARCHAR);"
        );
    }
    for (name, vintage_method) in [
        ("input_1", "aggregated"),
        ("input_2", "compact_profiles"),
        ("input_3", "aggregated"),
    ] {
        sql += &format!(
            "INSERT INTO asset VALUES ('{name}', 'conversion', '{vintage_method}', '3var', true,
                 {minimum_up_time}, {minimum_down_time}{max_value});
             INSERT INTO asset_both VALUES ('{name}', 2050, 2050, 1.0);
             INSERT INTO assets_profiles VALUES ('{name}', 2050, '{name}-availability-2050', 'availability');
             INSERT INTO profiles_rep_periods
                 SELECT 2050, 1, '{name}-availability-2050', t, 1.0 FROM range(1, {num_timesteps} + 1) r(t);"
        );
        if partitioned {
            sql += &format!(
                "INSERT INTO flow VALUES ('{name}', 'sink');
                 INSERT INTO assets_rep_periods_partitions VALUES ('{name}', 2050, 1, 'explicit', '3;4');
                 INSERT INTO flows_rep_periods_partitions VALUES ('{name}', 'sink', 2050, 1, 'explicit', '2;1;1;3');"
            );
        }
    }
    sql += "CREATE TABLE asset_commission AS SELECT asset, commission_year FROM asset_both;
            CREATE TABLE asset_milestone AS SELECT asset, milestone_year FROM asset_both;
            CREATE TABLE flow_commission AS SELECT from_asset, to_asset, 2050 AS commission_year FROM flow;
            CREATE TABLE flow_milestone AS SELECT from_asset, to_asset, 2050 AS milestone_year FROM flow;";
    connection.execute_batch(&sql).unwrap();
    connection
        .execute(
            "UPDATE rep_periods_data SET resolution = ?",
            duckdb::params![resolution],
        )
        .unwrap();

    populate_with_defaults(&connection).unwrap();
    EnergyProblem::new(connection)
}

/// Port of the `UC-ramping` run used by "Test maximum up time limits the consecutive on time".
fn uc_ramping_connection() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder_into(&connection, "UC-ramping");
    connection
}

// ---------------------------------------------------------------------------
// Test items
// ---------------------------------------------------------------------------

#[test]
fn test_3var_constraints_with_flexible_resolutions() {
    let connection = uc_ramping_connection();
    connection
        .execute_batch(
            "UPDATE asset
            SET unit_commitment = '3var',
                minimum_up_time = CASE asset
                    WHEN 'ccgt' THEN 5
                    WHEN 'smr' THEN 12
                    WHEN 'ocgt' THEN 3
                    ELSE minimum_up_time
                END,
                minimum_down_time = CASE asset
                    WHEN 'ccgt' THEN 1
                    WHEN 'smr' THEN 6
                    WHEN 'ocgt' THEN 2
                    ELSE minimum_down_time
                END,
                maximum_up_time = CASE asset
                    WHEN 'ccgt' THEN 6
                    WHEN 'smr' THEN 12
                    ELSE maximum_up_time
                END
            WHERE asset IN ('ccgt', 'smr', 'ocgt')",
        )
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    let energy_problem = EnergyProblem::new(connection);
    let connection = &energy_problem.connection;

    let ids = |table_name: &str, asset: &str| -> Vec<i32> {
        let mut statement = connection
            .prepare(&format!(
                "SELECT time_block_start FROM {table_name} WHERE asset = '{asset}' ORDER BY id"
            ))
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };

    assert_eq!(ids("var_units_on", "ocgt"), (1..=24).collect::<Vec<_>>());
    assert_eq!(ids("var_units_on", "smr"), [1, 7, 13, 19]);
    assert_eq!(ids("var_units_on", "ccgt"), [1, 4, 7, 10, 13, 16, 19, 22]);
    let time_block_ends: Vec<i32> = connection
        .prepare("SELECT time_block_end FROM var_start_up WHERE asset = 'ccgt' ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(time_block_ends, [2, 4, 8, 10, 14, 16, 20, 22]);

    let constraint_id = |table_name: &str, asset: &str, time_block_start: i32| -> i64 {
        connection
            .query_row(
                &format!(
                    "SELECT id FROM {table_name} WHERE asset = '{asset}' AND time_block_start = {time_block_start}"
                ),
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    let variable = |table_name: &str, asset: &str, time_block_start: i32| -> Expr {
        let id = constraint_id(table_name, asset, time_block_start);
        energy_problem.variable(table_name.strip_prefix("var_").unwrap(), id)
    };

    let logic_id = constraint_id("cons_unit_commitment_logic", "ccgt", 4);
    assert!(is_constraint_equal(
        &build_eq(
            variable("var_units_on", "ccgt", 4) - variable("var_units_on", "ccgt", 1),
            variable("var_start_up", "ccgt", 4) - variable("var_shut_down", "ccgt", 4)
        ),
        &energy_problem.model_constraint("unit_commitment_logic", logic_id),
    ));

    let up_id = constraint_id("cons_minimum_up_time", "smr", 7);
    assert!(is_constraint_equal(
        &build_le(
            variable("var_start_up", "smr", 1) + variable("var_start_up", "smr", 7),
            variable("var_units_on", "smr", 7)
        ),
        &energy_problem.model_constraint("minimum_up_time", up_id),
    ));

    let ccgt_up_id = constraint_id("cons_minimum_up_time", "ccgt", 7);
    assert!(is_constraint_equal(
        &build_le(
            variable("var_start_up", "ccgt", 4) + variable("var_start_up", "ccgt", 7),
            variable("var_units_on", "ccgt", 7)
        ),
        &energy_problem.model_constraint("minimum_up_time", ccgt_up_id),
    ));

    // Only the assets with a maximum up time get the constraint.
    assert!(ids("cons_maximum_up_time", "ocgt").is_empty());
    assert_eq!(ids("cons_maximum_up_time", "smr"), [1, 7, 13, 19]);
    assert_eq!(
        ids("cons_maximum_up_time", "ccgt"),
        [1, 4, 7, 10, 13, 16, 19, 22]
    );

    // The 6 h window of the ccgt block 7:9 starts at time step 2, so it covers the blocks 4:6 and 7:9.
    let ccgt_max_up_id = constraint_id("cons_maximum_up_time", "ccgt", 7);
    assert!(is_constraint_equal(
        &build_le(
            variable("var_units_on", "ccgt", 7),
            variable("var_start_up", "ccgt", 4) + variable("var_start_up", "ccgt", 7)
        ),
        &energy_problem.model_constraint("maximum_up_time", ccgt_max_up_id),
    ));

    let smr_max_up_id = constraint_id("cons_maximum_up_time", "smr", 13);
    assert!(is_constraint_equal(
        &build_le(
            variable("var_units_on", "smr", 13),
            variable("var_start_up", "smr", 7) + variable("var_start_up", "smr", 13)
        ),
        &energy_problem.model_constraint("maximum_up_time", smr_max_up_id),
    ));

    let ocgt_down_id = constraint_id(
        "cons_minimum_down_time_aggregated_vintage_method",
        "ocgt",
        5,
    );
    let available_units_id: i64 = connection
        .query_row(
            "SELECT id FROM expr_available_asset_units_aggregated_vintage_method WHERE asset = 'ocgt' AND milestone_year = 2030",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let available_units =
        energy_problem.available_asset_units_aggregated_vintage_method(available_units_id);
    assert!(is_constraint_equal(
        &build_le(
            variable("var_shut_down", "ocgt", 4) + variable("var_shut_down", "ocgt", 5),
            available_units - variable("var_units_on", "ocgt", 5)
        ),
        &energy_problem
            .model_constraint("minimum_down_time_aggregated_vintage_method", ocgt_down_id),
    ));
}

#[test]
fn test_minimum_up_down_time_constraints_with_different_durations() {
    let minimum_up_time = 2;
    let minimum_down_time = 4;
    let energy_problem = create_minimum_up_down_time_problem(
        1.0,
        MinUpDownTimeOptions {
            minimum_up_time,
            minimum_down_time,
            ..Default::default()
        },
    );

    let var_units_on = |i: i64| energy_problem.variable("units_on", i);
    let var_start_up = |i: i64| energy_problem.variable("start_up", i);
    let var_shut_down = |i: i64| energy_problem.variable("shut_down", i);

    let window_constraints = |variable: &dyn Fn(i64) -> Expr,
                              units: &dyn Fn(i64) -> Expr,
                              blocks: &[std::ops::RangeInclusive<i64>],
                              duration: i64| {
        blocks
            .iter()
            .flat_map(|block| {
                let first = *block.start();
                block
                    .clone()
                    .map(move |i| window(variable, first.max(i - duration + 1)..=i, units(i)))
            })
            .collect::<Vec<_>>()
    };

    let expected_up_time = window_constraints(
        &var_start_up,
        &var_units_on,
        &[1..=9, 10..=18, 19..=27],
        minimum_up_time.into(),
    );
    assert!(is_constraint_equal_vec(
        &expected_up_time,
        &energy_problem.get_cons_object("minimum_up_time")
    ));

    let down_time_constraints = |blocks: &[std::ops::RangeInclusive<i64>]| {
        window_constraints(
            &var_shut_down,
            &|i| 1.0 - var_units_on(i),
            blocks,
            minimum_down_time.into(),
        )
    };

    let expected_aggregated_down_time = down_time_constraints(&[1..=9, 19..=27]);
    assert!(is_constraint_equal_vec(
        &expected_aggregated_down_time,
        &energy_problem.get_cons_object("minimum_down_time_aggregated_vintage_method"),
    ));

    let expected_compact_down_time = down_time_constraints(&[10..=18]);
    assert!(is_constraint_equal_vec(
        &expected_compact_down_time,
        &energy_problem.get_cons_object("minimum_down_time_compact_vintage_method"),
    ));
}

/// Expected `sum(variable[j] for j in range) <= rhs` constraints of the explicit upstream lists.
fn window(
    variable: &dyn Fn(i64) -> Expr,
    range: std::ops::RangeInclusive<i64>,
    rhs: Expr,
) -> ConstraintObject {
    build_le(sum(range.map(variable)), rhs)
}

#[test]
fn test_minimum_up_down_time_constraints() {
    let energy_problem = create_minimum_up_down_time_problem(
        1.0,
        MinUpDownTimeOptions {
            partitioned: true,
            ..Default::default()
        },
    );

    // Test the constraints
    let var_units_on = |i: i64| energy_problem.variable("units_on", i);
    let var_start_up = |i: i64| energy_problem.variable("start_up", i);
    let var_shut_down = |i: i64| energy_problem.variable("shut_down", i);

    let expected_cons = [
        build_le(var_start_up(1), var_units_on(1)),
        build_le(var_start_up(1) + var_start_up(2), var_units_on(2)),
        build_le(var_start_up(3), var_units_on(3)),
        build_le(var_start_up(3) + var_start_up(4), var_units_on(4)),
        build_le(var_start_up(5), var_units_on(5)),
        build_le(var_start_up(5) + var_start_up(6), var_units_on(6)),
    ];
    let observed_cons = energy_problem.get_cons_object("minimum_up_time");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));

    let expected_cons = [
        build_le(var_shut_down(1), 1.0 - var_units_on(1)),
        build_le(var_shut_down(1) + var_shut_down(2), 1.0 - var_units_on(2)),
        build_le(var_shut_down(5), 1.0 - var_units_on(5)),
        build_le(var_shut_down(5) + var_shut_down(6), 1.0 - var_units_on(6)),
    ];
    let observed_cons =
        energy_problem.get_cons_object("minimum_down_time_aggregated_vintage_method");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));

    let expected_cons = [
        build_le(var_shut_down(3), 1.0 - var_units_on(3)),
        build_le(var_shut_down(3) + var_shut_down(4), 1.0 - var_units_on(4)),
    ];
    let observed_cons = energy_problem.get_cons_object("minimum_down_time_compact_vintage_method");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));
}

#[test]
fn test_minimum_up_down_time_constraints_with_resolution_2_0() {
    let energy_problem = create_minimum_up_down_time_problem(2.0, Default::default());

    let var_units_on = |i: i64| energy_problem.variable("units_on", i);
    let var_start_up = |i: i64| energy_problem.variable("start_up", i);
    let var_shut_down = |i: i64| energy_problem.variable("shut_down", i);

    // The upstream list is written out explicitly: in each block the first constraint
    // contains one start-up and every following one the previous and the current.
    let explicit = |variable: &dyn Fn(i64) -> Expr,
                    rhs: &dyn Fn(i64) -> Expr,
                    blocks: &[std::ops::RangeInclusive<i64>]| {
        blocks
            .iter()
            .flat_map(|block| {
                let first = *block.start();
                block
                    .clone()
                    .map(move |i| window(variable, first.max(i - 1)..=i, rhs(i)))
            })
            .collect::<Vec<_>>()
    };

    let expected_cons = explicit(&var_start_up, &var_units_on, &[1..=9, 10..=18, 19..=27]);
    let observed_cons = energy_problem.get_cons_object("minimum_up_time");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));

    let expected_cons = explicit(
        &var_shut_down,
        &|i| 1.0 - var_units_on(i),
        &[1..=9, 19..=27],
    );
    let observed_cons =
        energy_problem.get_cons_object("minimum_down_time_aggregated_vintage_method");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));

    let expected_cons = explicit(&var_shut_down, &|i| 1.0 - var_units_on(i), &[10..=18]);
    let observed_cons = energy_problem.get_cons_object("minimum_down_time_compact_vintage_method");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));
}

#[test]
fn test_minimum_up_down_time_constraints_with_resolution_0_5() {
    let energy_problem = create_minimum_up_down_time_problem(0.5, Default::default());

    let var_units_on = |i: i64| energy_problem.variable("units_on", i);
    let var_start_up = |i: i64| energy_problem.variable("start_up", i);
    let var_shut_down = |i: i64| energy_problem.variable("shut_down", i);

    // The upstream list is written out explicitly: the windows grow from the block
    // start up to eight blocks (4 h / 0.5 h).
    let explicit = |variable: &dyn Fn(i64) -> Expr,
                    rhs: &dyn Fn(i64) -> Expr,
                    blocks: &[std::ops::RangeInclusive<i64>]| {
        blocks
            .iter()
            .flat_map(|block| {
                let first = *block.start();
                block
                    .clone()
                    .map(move |i| window(variable, first.max(i - 7)..=i, rhs(i)))
            })
            .collect::<Vec<_>>()
    };

    let expected_cons = explicit(&var_start_up, &var_units_on, &[1..=9, 10..=18, 19..=27]);
    let observed_cons = energy_problem.get_cons_object("minimum_up_time");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));

    let expected_cons = explicit(
        &var_shut_down,
        &|i| 1.0 - var_units_on(i),
        &[1..=9, 19..=27],
    );
    let observed_cons =
        energy_problem.get_cons_object("minimum_down_time_aggregated_vintage_method");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));

    let expected_cons = explicit(&var_shut_down, &|i| 1.0 - var_units_on(i), &[10..=18]);
    let observed_cons = energy_problem.get_cons_object("minimum_down_time_compact_vintage_method");
    assert!(is_constraint_equal_vec(&expected_cons, &observed_cons));
}

#[test]
fn test_maximum_up_time_constraints_are_not_created_without_maximum_up_time() {
    let energy_problem = create_minimum_up_down_time_problem(1.0, Default::default());

    assert_eq!(energy_problem.num_rows("maximum_up_time"), 0);
    assert!(energy_problem.get_cons_object("maximum_up_time").is_empty());

    let num_constraints = energy_problem.num_constraints();
    let connection = energy_problem.connection;
    connection
        .execute_batch("ALTER TABLE asset DROP COLUMN maximum_up_time")
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    let energy_problem = EnergyProblem::new(connection);

    assert_eq!(energy_problem.num_rows("maximum_up_time"), 0);
    assert!(energy_problem.get_cons_object("maximum_up_time").is_empty());
    assert_eq!(energy_problem.num_constraints(), num_constraints);
}

#[test]
fn test_maximum_up_time_is_ignored_without_3var_unit_commitment() {
    let connection = uc_ramping_connection();
    connection
        .execute_batch("UPDATE asset SET maximum_up_time = 4")
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    let energy_problem = EnergyProblem::new(connection);

    assert_eq!(energy_problem.num_rows("maximum_up_time"), 0);
    assert!(energy_problem.get_cons_object("maximum_up_time").is_empty());
}

#[test]
fn test_maximum_up_time_constraints_with_different_resolutions() {
    let maximum_up_time = 3;
    // The window is rounded up to whole blocks: ceil(3 / resolution).
    for (resolution, window_blocks) in [(1.0, 3), (2.0, 2), (0.5, 6)] {
        let energy_problem = create_minimum_up_down_time_problem(
            resolution,
            MinUpDownTimeOptions {
                minimum_up_time: 2,
                maximum_up_time: Some(maximum_up_time),
                ..Default::default()
            },
        );
        let var_units_on = |i: i64| energy_problem.variable("units_on", i);
        let var_start_up = |i: i64| energy_problem.variable("start_up", i);

        let expected_cons: Vec<_> = [1..=9, 10..=18, 19..=27]
            .into_iter()
            .flat_map(|block| {
                let first = *block.start();
                block.map(move |i| (first, i))
            })
            .map(|(first, i)| {
                build_le(
                    var_units_on(i),
                    sum((first.max(i - window_blocks + 1)..=i).map(var_start_up)),
                )
            })
            .collect();
        assert!(
            is_constraint_equal_vec(
                &expected_cons,
                &energy_problem.get_cons_object("maximum_up_time"),
            ),
            "resolution {resolution}"
        );
    }
}

#[test]
fn test_maximum_up_time_constraints_with_partitioned_blocks() {
    // Each asset has the blocks 1:3 and 4:7, so the window of the second block
    // only reaches the first block when the maximum up time is at least 4.
    let energy_problem = create_minimum_up_down_time_problem(
        1.0,
        MinUpDownTimeOptions {
            partitioned: true,
            minimum_up_time: 2,
            maximum_up_time: Some(3),
            ..Default::default()
        },
    );
    let var_units_on = |i: i64| energy_problem.variable("units_on", i);
    let var_start_up = |i: i64| energy_problem.variable("start_up", i);

    let expected_cons: Vec<_> = (1..=6)
        .map(|i| build_le(var_units_on(i), var_start_up(i)))
        .collect();
    assert!(is_constraint_equal_vec(
        &expected_cons,
        &energy_problem.get_cons_object("maximum_up_time"),
    ));

    let energy_problem = create_minimum_up_down_time_problem(
        1.0,
        MinUpDownTimeOptions {
            partitioned: true,
            minimum_up_time: 2,
            maximum_up_time: Some(4),
            ..Default::default()
        },
    );
    let var_units_on = |i: i64| energy_problem.variable("units_on", i);
    let var_start_up = |i: i64| energy_problem.variable("start_up", i);

    let expected_cons = [
        build_le(var_units_on(1), var_start_up(1)),
        build_le(var_units_on(2), var_start_up(1) + var_start_up(2)),
        build_le(var_units_on(3), var_start_up(3)),
        build_le(var_units_on(4), var_start_up(3) + var_start_up(4)),
        build_le(var_units_on(5), var_start_up(5)),
        build_le(var_units_on(6), var_start_up(5) + var_start_up(6)),
    ];
    assert!(is_constraint_equal_vec(
        &expected_cons,
        &energy_problem.get_cons_object("maximum_up_time"),
    ));
}

#[cfg(feature = "highs-solver")]
#[test]
fn test_maximum_up_time_limits_the_consecutive_on_time() {
    use tulipa_energy_model::run_scenario::{run_scenario, ScenarioResult};
    use tulipa_energy_model::solve_model::highs::HighsSolver;
    use tulipa_energy_model::solve_model::TerminationStatus;

    fn solve_uc_ramping(ocgt_maximum_up_time: Option<i32>) -> (ScenarioResult, Vec<f64>) {
        let connection = uc_ramping_connection();
        connection
            .execute_batch(
                "UPDATE asset SET unit_commitment = '3var' WHERE asset IN ('ccgt', 'smr', 'ocgt')",
            )
            .unwrap();
        if let Some(value) = ocgt_maximum_up_time {
            connection
                .execute(
                    "UPDATE asset SET maximum_up_time = ? WHERE asset = 'ocgt'",
                    duckdb::params![value],
                )
                .unwrap();
        }
        let mut parameters = tulipa_energy_model::default_parameters("HiGHS");
        parameters.insert("output_flag".into(), false.into());
        parameters.insert("mip_rel_gap".into(), 0.0.into());
        parameters.insert("mip_feasibility_tolerance".into(), 1e-5.into());
        let energy_problem =
            run_scenario(&connection, &HighsSolver { parameters }, None, false).unwrap();
        assert!(energy_problem.result.solution.is_some());
        let ocgt_units_on = connection
            .prepare(
                "SELECT solution FROM var_units_on WHERE asset = 'ocgt' ORDER BY time_block_start",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        (energy_problem, ocgt_units_on)
    }

    // The ocgt has hourly blocks and at most one unit on, so the longest run of
    // consecutive hours on is bounded by the maximum up time.
    fn longest_on_run(units_on: &[f64]) -> usize {
        let mut longest = 0;
        let mut current = 0;
        for &value in units_on {
            current = if value > 0.5 { current + 1 } else { 0 };
            longest = longest.max(current);
        }
        longest
    }

    let objective_value =
        |result: &ScenarioResult| result.result.solution.as_ref().unwrap().objective;
    let baseline_objective = 302419.52581;

    let (energy_problem, ocgt_units_on) = solve_uc_ramping(None);
    assert_eq!(energy_problem.result.status, TerminationStatus::Optimal);
    assert!((objective_value(&energy_problem) - baseline_objective).abs() <= 1e-5);
    assert_eq!(longest_on_run(&ocgt_units_on), 3);

    let (energy_problem, ocgt_units_on) = solve_uc_ramping(Some(2));
    assert_eq!(energy_problem.result.status, TerminationStatus::Optimal);
    assert!((objective_value(&energy_problem) - 302847.52306).abs() <= 1e-5);
    assert_eq!(longest_on_run(&ocgt_units_on), 2);

    // A maximum up time longer than the horizon does not change the optimal cost.
    let (energy_problem, _) = solve_uc_ramping(Some(1000));
    assert_eq!(energy_problem.result.status, TerminationStatus::Optimal);
    assert!((objective_value(&energy_problem) - baseline_objective).abs() <= 1e-5);
}
