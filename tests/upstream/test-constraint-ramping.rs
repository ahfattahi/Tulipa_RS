//! Port of upstream `test/test-constraint-ramping.jl`.
//!
//! JuMP constraint objects are compared through the compiled sparse rows: the
//! expected constraints are built like `JuMP.@build_constraint` (all terms on
//! the left-hand side, the constant moved to the set) and compared with the
//! rows attached to the upstream constraint name. The constraint expressions
//! upstream attaches to `cons_max_ramp_*` (`:outgoing`, `:units_on`,
//! `:flow_above_min_operating_point`) and the `:min_outgoing_flow_duration`
//! coefficient are rebuilt from the database tables with upstream's rules.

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

/// `_multi_year_fixture()`
fn multi_year_fixture() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder(
        &connection,
        format!("{INPUT_FOLDER}/Multi-year Investments"),
    )
    .unwrap();
    connection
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

impl std::ops::Neg for Expr {
    type Output = Expr;
    fn neg(self) -> Expr {
        (-1.0) * self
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

/// `JuMP.@build_constraint(lhs >= rhs)`
fn build_ge(lhs: Expr, rhs: impl Into<Expr>) -> ConstraintObject {
    build_constraint(lhs, rhs.into(), Set::GreaterThan)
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

    /// `JuMP.constraint_object(model[name][id])`
    fn model_constraint(&self, name: &str, id: i64) -> ConstraintObject {
        self.constraint_object(self.constraint_rows(name)[usize::try_from(id - 1).unwrap()])
    }

    /// `_verify_constraint_using_id(model, cons_name, id, expected_cons)`
    fn verify_constraint_using_id(
        &self,
        cons_name: &str,
        id: i64,
        expected_cons: &ConstraintObject,
    ) -> bool {
        is_constraint_equal(expected_cons, &self.model_constraint(cons_name, id))
    }

    /// `length(collect(energy_problem.constraints[key].indices))`
    fn num_rows(&self, key: &str) -> usize {
        self.connection
            .query_row(&format!("SELECT count(*) FROM cons_{key}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// Sums `variables[key]` per constraint row of `cons_{table}` from an `(cons id, var id, coefficient)` query.
    fn row_expressions(&self, table: &str, key: &str, query: &str) -> Vec<Expr> {
        let mut expressions = vec![Expr::default(); self.num_rows(table)];
        let mut statement = self.connection.prepare(query).unwrap();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let cons_id: i64 = row.get(0).unwrap();
            let var_id: i64 = row.get(1).unwrap();
            let coefficient: f64 = row.get(2).unwrap();
            let index = usize::try_from(cons_id - 1).unwrap();
            expressions[index] =
                expressions[index].clone() + coefficient * self.variable(key, var_id);
        }
        expressions
    }

    /// `energy_problem.constraints[table].expressions[:outgoing]`: the outgoing flows of
    /// the asset overlapping each block, weighted by their capacity coefficient.
    fn outgoing(&self, table: &str) -> Vec<Expr> {
        self.row_expressions(
            table,
            "flow",
            &format!(
                "SELECT c.id, v.id, ANY_VALUE(v.capacity_coefficient)
                 FROM cons_{table} c JOIN var_flow v
                   ON c.asset = v.from_asset AND c.milestone_year = v.milestone_year
                   AND c.rep_period = v.rep_period
                   AND c.time_block_start <= v.time_block_end AND v.time_block_start <= c.time_block_end
                 GROUP BY c.id, v.id ORDER BY c.id, v.id"
            ),
        )
    }

    /// `energy_problem.constraints[table].expressions[:units_on]`
    fn units_on(&self, table: &str) -> Vec<Expr> {
        self.row_expressions(
            table,
            "units_on",
            &format!(
                "SELECT c.id, u.id, 1.0
                 FROM cons_{table} c JOIN var_units_on u
                   ON c.asset = u.asset AND c.milestone_year = u.milestone_year
                   AND c.rep_period = u.rep_period
                   AND c.time_block_start <= u.time_block_end AND u.time_block_start <= c.time_block_end
                 GROUP BY c.id, u.id ORDER BY c.id, u.id"
            ),
        )
    }

    /// `energy_problem.constraints[table].coefficients[:min_outgoing_flow_duration]`
    fn min_outgoing_flow_duration(&self, table: &str) -> Vec<f64> {
        self.connection
            .prepare(&format!(
                "SELECT (SELECT MIN(v.time_block_end - v.time_block_start + 1) FROM var_flow v
                          WHERE v.from_asset = c.asset AND v.milestone_year = c.milestone_year
                            AND v.rep_period = c.rep_period)::DOUBLE
                 FROM cons_{table} c ORDER BY c.id"
            ))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// `energy_problem.constraints[:max_ramp_with_unit_commitment].expressions[:flow_above_min_operating_point]`:
    /// `outgoing - mean(availability profile) * capacity * min_operating_point * units_on`.
    fn flow_above_min_operating_point(&self) -> Vec<Expr> {
        let table = "max_ramp_with_unit_commitment";
        let factors: Vec<f64> = self
            .connection
            .prepare(&format!(
                "SELECT COALESCE((
                         SELECT AVG(p.value) FROM assets_profiles ap JOIN profiles_rep_periods p
                           ON ap.profile_name = p.profile_name
                         WHERE ap.asset = c.asset AND ap.commission_year = c.milestone_year
                           AND ap.profile_type = 'availability'
                           AND p.milestone_year = c.milestone_year AND p.rep_period = c.rep_period
                           AND p.timestep BETWEEN c.time_block_start AND c.time_block_end
                     ), 1.0) * a.capacity * a.min_operating_point
                 FROM cons_{table} c JOIN asset a ON c.asset = a.asset ORDER BY c.id"
            ))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        self.outgoing(table)
            .into_iter()
            .zip(self.units_on(table))
            .zip(factors)
            .map(|((outgoing, units_on), factor)| outgoing - factor * units_on)
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Port of the ConsRampingSetup snippet
// ---------------------------------------------------------------------------

/// Keyword arguments of `create_ramping_problem`.
struct RampingOptions {
    unit_commitment: &'static str,
    initial_units: f64,
    capacity: f64,
    min_operating_point: f64,
    max_ramp_up: f64,
    max_ramp_down: f64,
    num_timesteps: i32,
    partition: i32,
}

impl Default for RampingOptions {
    fn default() -> Self {
        Self {
            unit_commitment: "none",
            initial_units: 10.0,
            capacity: 100.0,
            min_operating_point: 0.0,
            max_ramp_up: 0.5,
            max_ramp_down: 0.5,
            num_timesteps: 3,
            partition: 1,
        }
    }
}

/// Reproduces the tables that upstream's TulipaBuilder (`TB.create_connection`) and
/// TulipaClustering (`TC.cluster!` with one representative period) setup writes.
fn create_ramping_problem(options: RampingOptions) -> EnergyProblem {
    let RampingOptions {
        unit_commitment,
        initial_units,
        capacity,
        min_operating_point,
        max_ramp_up,
        max_ramp_down,
        num_timesteps,
        partition,
    } = options;
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(&format!(
            "CREATE TABLE asset (asset VARCHAR, capacity DOUBLE, max_ramp_down DOUBLE,
                 max_ramp_up DOUBLE, min_operating_point DOUBLE, ramping BOOLEAN, type VARCHAR,
                 unit_commitment VARCHAR, unit_commitment_integer BOOLEAN);
             INSERT INTO asset VALUES
                 ('demand', 0.0, 0.0, 0.0, 0.0, false, 'consumer', 'none', false),
                 ('plant', {capacity}, {max_ramp_down}, {max_ramp_up}, {min_operating_point},
                  true, 'producer', '{unit_commitment}', true);
             CREATE TABLE asset_both (asset VARCHAR, commission_year INTEGER,
                 initial_units DOUBLE, milestone_year INTEGER);
             INSERT INTO asset_both VALUES ('demand', 2030, 0.0, 2030), ('plant', 2030, {initial_units}, 2030);
             CREATE TABLE asset_commission (asset VARCHAR, commission_year INTEGER);
             INSERT INTO asset_commission VALUES ('demand', 2030), ('plant', 2030);
             CREATE TABLE asset_milestone (asset VARCHAR, milestone_year INTEGER, peak_demand DOUBLE);
             INSERT INTO asset_milestone VALUES ('demand', 2030, 1000.0), ('plant', 2030, 0.0);
             CREATE TABLE assets_profiles (asset VARCHAR, commission_year INTEGER,
                 profile_name VARCHAR, profile_type VARCHAR);
             INSERT INTO assets_profiles VALUES ('plant', 2030, 'plant-availability-2030', 'availability');
             CREATE TABLE flow (from_asset VARCHAR, to_asset VARCHAR);
             INSERT INTO flow VALUES ('plant', 'demand');
             CREATE TABLE flow_both (from_asset VARCHAR, to_asset VARCHAR,
                 commission_year INTEGER, milestone_year INTEGER);
             CREATE TABLE flow_commission (commission_year INTEGER, from_asset VARCHAR, to_asset VARCHAR);
             INSERT INTO flow_commission VALUES (2030, 'plant', 'demand');
             CREATE TABLE flow_milestone (from_asset VARCHAR, milestone_year INTEGER, to_asset VARCHAR);
             INSERT INTO flow_milestone VALUES ('plant', 2030, 'demand');
             CREATE TABLE profiles_rep_periods (rep_period INTEGER, timestep INTEGER,
                 milestone_year INTEGER, profile_name VARCHAR, value DOUBLE);
             INSERT INTO profiles_rep_periods
                 SELECT 1, t, 2030, 'plant-availability-2030', 1.0 FROM range(1, {num_timesteps} + 1) r(t);
             CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER,
                 num_timesteps INTEGER, resolution DOUBLE);
             INSERT INTO rep_periods_data VALUES (2030, 1, {num_timesteps}, 1.0);
             CREATE TABLE rep_periods_mapping (milestone_year INTEGER, period INTEGER,
                 rep_period INTEGER, weight DOUBLE, scenario INTEGER);
             INSERT INTO rep_periods_mapping VALUES (2030, 1, 1, 1.0, 1);
             CREATE TABLE timeframe_data (milestone_year INTEGER, period INTEGER, num_timesteps INTEGER);
             INSERT INTO timeframe_data VALUES (2030, 1, {num_timesteps});"
        ))
        .unwrap();
    if partition > 1 {
        connection
            .execute_batch(&format!(
                "CREATE OR REPLACE TABLE assets_rep_periods_partitions AS
                 SELECT * FROM (VALUES
                     ('plant', 2030, 1, '{partition}', 'uniform')
                 ) AS partitions(asset, milestone_year, rep_period, partition, specification)"
            ))
            .unwrap();
        connection
            .execute_batch(&format!(
                "CREATE OR REPLACE TABLE flows_rep_periods_partitions AS
                 SELECT * FROM (VALUES
                     ('plant', 'demand', 2030, 1, '{partition}', 'uniform')
                 ) AS partitions(from_asset, to_asset, milestone_year, rep_period, partition, specification)"
            ))
            .unwrap();
    }
    populate_with_defaults(&connection).unwrap();
    EnergyProblem::new(connection)
}

fn ids(connection: &Connection, query: &str) -> Vec<i64> {
    connection
        .prepare(query)
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn test_non_uc_ramping_scales_with_available_units() {
    let energy_problem = create_ramping_problem(RampingOptions::default());
    let connection = &energy_problem.connection;

    assert_eq!(
        energy_problem.num_rows("max_ramp_without_unit_commitment_aggregated_vintage_method"),
        3
    );
    assert!(ids(
        connection,
        "SELECT id FROM cons_max_ramp_without_unit_commitment_compact_vintage_method"
    )
    .is_empty());

    let up_constraint = energy_problem.model_constraint(
        "max_ramp_up_without_unit_commitment_aggregated_vintage_method",
        2,
    );
    let down_constraint = energy_problem.model_constraint(
        "max_ramp_down_without_unit_commitment_aggregated_vintage_method",
        2,
    );
    assert!(matches!(up_constraint.set, Set::LessThan(upper) if isapprox(upper, 500.0)));
    assert!(matches!(down_constraint.set, Set::GreaterThan(lower) if isapprox(lower, -500.0)));
}

#[test]
fn test_uc_assets_are_excluded_from_non_uc_ramping() {
    let energy_problem = create_ramping_problem(RampingOptions {
        unit_commitment: "basic",
        initial_units: 1.0,
        ..Default::default()
    });
    assert!(ids(
        &energy_problem.connection,
        "SELECT id FROM cons_max_ramp_without_unit_commitment_aggregated_vintage_method"
    )
    .is_empty());
    assert_eq!(energy_problem.num_rows("max_ramp_with_unit_commitment"), 3);
}

#[test]
fn test_clustered_uc_ramping_limits_start_up_and_shut_down_output() {
    let energy_problem = create_ramping_problem(RampingOptions {
        unit_commitment: "basic",
        initial_units: 2.0,
        capacity: 200.0,
        min_operating_point: 0.75,
        max_ramp_up: 0.1,
        max_ramp_down: 0.1,
        ..Default::default()
    });
    let units_on = energy_problem.units_on("max_ramp_with_unit_commitment");
    let flow_above_min = energy_problem.flow_above_min_operating_point();

    let expected_start_up = build_le(
        flow_above_min[1].clone(),
        200.0 * (0.1 * units_on[1].clone() + 0.15 * units_on[0].clone()),
    );
    assert!(energy_problem.verify_constraint_using_id(
        "max_output_flow_during_start_up",
        2,
        &expected_start_up
    ));

    let expected_shut_down = build_le(
        flow_above_min[0].clone(),
        200.0 * (0.1 * units_on[0].clone() + 0.15 * units_on[1].clone()),
    );
    assert!(energy_problem.verify_constraint_using_id(
        "max_output_flow_during_shut_down",
        2,
        &expected_shut_down
    ));
}

#[test]
fn test_clustered_uc_ramping_scales_and_clamps_flexible_blocks() {
    let energy_problem = create_ramping_problem(RampingOptions {
        unit_commitment: "3var",
        initial_units: 2.0,
        capacity: 200.0,
        min_operating_point: 0.75,
        max_ramp_up: 0.1,
        max_ramp_down: 0.2,
        num_timesteps: 4,
        partition: 2,
    });
    let units_on = energy_problem.units_on("max_ramp_with_unit_commitment");
    let flow_above_min = energy_problem.flow_above_min_operating_point();

    let expected_start_up = build_le(
        flow_above_min[1].clone(),
        200.0 * (0.2 * units_on[1].clone() + 0.05 * units_on[0].clone()),
    );
    assert!(energy_problem.verify_constraint_using_id(
        "max_output_flow_during_start_up",
        2,
        &expected_start_up
    ));

    let expected_shut_down = build_le(
        flow_above_min[0].clone(),
        200.0 * 0.25 * units_on[0].clone(),
    );
    assert!(energy_problem.verify_constraint_using_id(
        "max_output_flow_during_shut_down",
        2,
        &expected_shut_down
    ));
}

#[test]
fn test_compact_vintage_ramping_uses_available_vintages() {
    let connection = multi_year_fixture();
    connection
        .execute_batch(
            "UPDATE asset
             SET ramping = true, max_ramp_up = 0.5, max_ramp_down = 0.5
             WHERE asset IN ('wind', 'ccgt')",
        )
        .unwrap();
    connection
        .execute_batch(
            "UPDATE profiles_rep_periods
             SET value = CASE profile_name
                 WHEN 'availability-wind2020' THEN 0.2
                 WHEN 'availability-wind2030' THEN 0.5
             END
             WHERE milestone_year = 2030
                 AND profile_name IN ('availability-wind2020', 'availability-wind2030')",
        )
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    let energy_problem = EnergyProblem::new(connection);
    let connection = &energy_problem.connection;

    let table = "max_ramp_without_unit_commitment_compact_vintage_method";
    let investment_id = ids(
        connection,
        "SELECT id FROM var_assets_investment
         WHERE asset = 'wind' AND milestone_year = 2030",
    );
    assert_eq!(investment_id.len(), 1);
    let decommission_id = ids(
        connection,
        "SELECT id FROM var_assets_decommission
         WHERE asset = 'wind' AND milestone_year = 2030 AND commission_year = 2020",
    );
    assert_eq!(decommission_id.len(), 1);
    let investment = energy_problem.variable("assets_investment", investment_id[0]);
    let decommission = energy_problem.variable("assets_decommission", decommission_id[0]);

    let outgoing = energy_problem.outgoing(table);
    let min_outgoing_flow_duration = energy_problem.min_outgoing_flow_duration(table);

    for (asset, ramp_limit) in [
        (
            "wind",
            Expr::from(0.6) + 12.5 * investment - 5.0 * decommission,
        ),
        ("ccgt", Expr::from(400.0)),
    ] {
        let rows: Vec<(i64, i32, i32)> = connection
            .prepare(&format!(
                "SELECT id, time_block_start, time_block_end
                 FROM cons_{table}
                 WHERE asset = '{asset}' AND milestone_year = 2030 AND rep_period = 1
                     AND time_block_start IN (1, 2)
                 ORDER BY time_block_start"
            ))
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let [previous, current] = rows[..] else {
            panic!("expected two rows, got {rows:?}")
        };
        assert_eq!((previous.1, previous.2), (1, 1));
        assert_eq!((current.1, current.2), (2, 2));
        let index = |id: i64| usize::try_from(id - 1).unwrap();
        assert_eq!(min_outgoing_flow_duration[index(current.0)], 1.0);
        let expected_up = build_le(
            outgoing[index(current.0)].clone() - outgoing[index(previous.0)].clone(),
            ramp_limit.clone(),
        );
        let expected_down = build_ge(
            outgoing[index(current.0)].clone() - outgoing[index(previous.0)].clone(),
            -ramp_limit,
        );
        assert!(energy_problem.verify_constraint_using_id(
            "max_ramp_up_without_unit_commitment_compact_vintage_method",
            current.0,
            &expected_up,
        ));
        assert!(energy_problem.verify_constraint_using_id(
            "max_ramp_down_without_unit_commitment_compact_vintage_method",
            current.0,
            &expected_down,
        ));
    }
}
