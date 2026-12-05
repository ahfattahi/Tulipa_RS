//! Port of upstream `test/test-constraint-storage-min-max-level.jl`.
//!
//! Upstream builds the inputs with TulipaBuilder, TulipaClustering and
//! `_create_table_for_tests` (`create_storage_bounds_problem`). Neither package
//! exists in Rust, so the resulting input tables (everything before
//! `populate_with_defaults!`) are snapshotted by
//! `tests/reference/storage-balance-min-max-inflows-inputs.jl` into
//! `tests/fixtures/upstream-storage-tests/storage-min-max-*.sql`.

use std::collections::{BTreeMap, BTreeSet};

use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};

// --- Port of the `CommonSetup` helpers used by this file (test/utils.jl) ---

struct EnergyProblem {
    connection: Connection,
    compiled: CompiledModel,
    rows: Vec<BTreeMap<usize, f64>>,
}

/// `populate_with_defaults!` + `EnergyProblem` + `create_model!`.
fn create_energy_problem(input_sql: &str) -> EnergyProblem {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(input_sql).unwrap();
    let compiled = compile_model_with_metadata(&connection).unwrap();
    let model = &compiled.model;
    let mut rows = vec![BTreeMap::new(); model.constraints.len()];
    for column in 0..model.variables.len() {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            *rows[model.row_indices[offset]].entry(column).or_insert(0.0) += model.values[offset];
        }
    }
    EnergyProblem {
        connection,
        compiled,
        rows,
    }
}

impl EnergyProblem {
    /// `energy_problem.variables[name].container` as model columns.
    fn container(&self, table_name: &str) -> Vec<usize> {
        self.compiled
            .variable_tables
            .iter()
            .find(|table| table.table_name == table_name)
            .unwrap()
            .variables
            .iter()
            .map(|variable| variable.0)
            .collect()
    }

    /// `energy_problem.variables[name].container[id]`
    fn variable(&self, table_name: &str, id: i64) -> Expression {
        Expression::variable(self.container(table_name)[index(id)])
    }

    /// `energy_problem.expressions[:available_energy_capacity_aggregated_vintage_method].expressions[:energy_capacity][id]`
    fn capacity(&self, id: i64) -> Expression {
        let expression = &self.compiled.energy_capacity[index(id)];
        expression
            .terms
            .iter()
            .fold(Expression::constant(expression.constant), |sum, term| {
                sum.add(&Expression::variable(term.0 .0), term.1)
            })
    }

    /// `energy_problem.model[name]` as model rows.
    fn model_rows(&self, name: &str) -> &[usize] {
        &self
            .compiled
            .constraint_attachments
            .iter()
            .find(|attachment| attachment.name == name)
            .unwrap()
            .rows
    }

    /// `_get_cons_object(energy_problem.model, name)`
    fn get_cons_object(&self, name: &str) -> Vec<ConstraintObject> {
        self.model_rows(name)
            .iter()
            .map(|&row| {
                let constraint = &self.compiled.model.constraints[row];
                let (sense, rhs) = if constraint.lower == constraint.upper {
                    (Sense::EqualTo, constraint.lower)
                } else if constraint.lower == f64::NEG_INFINITY {
                    (Sense::LessThan, constraint.upper)
                } else if constraint.upper == f64::INFINITY {
                    (Sense::GreaterThan, constraint.lower)
                } else {
                    panic!("ranged constraint {}", constraint.name)
                };
                ConstraintObject {
                    terms: self.rows[row].clone(),
                    sense,
                    rhs,
                }
            })
            .collect()
    }
}

fn index(id: i64) -> usize {
    usize::try_from(id - 1).unwrap()
}

/// A JuMP affine expression.
#[derive(Clone, Debug, Default)]
struct Expression {
    constant: f64,
    terms: BTreeMap<usize, f64>,
}

impl Expression {
    fn constant(value: f64) -> Self {
        Self {
            constant: value,
            terms: BTreeMap::new(),
        }
    }

    fn variable(column: usize) -> Self {
        Self {
            constant: 0.0,
            terms: BTreeMap::from([(column, 1.0)]),
        }
    }

    /// `JuMP.add_to_expression!(self, other, factor)`
    fn add(mut self, other: &Expression, factor: f64) -> Self {
        self.constant += factor * other.constant;
        for (&column, &coefficient) in &other.terms {
            *self.terms.entry(column).or_insert(0.0) += factor * coefficient;
        }
        self
    }

    fn scale(&self, factor: f64) -> Self {
        Expression::default().add(self, factor)
    }
}

#[derive(Debug, PartialEq)]
enum Sense {
    LessThan,
    EqualTo,
    GreaterThan,
}

#[derive(Debug)]
struct ConstraintObject {
    terms: BTreeMap<usize, f64>,
    sense: Sense,
    rhs: f64,
}

/// `JuMP.@build_constraint(lhs <sense> rhs)`
fn build_constraint(lhs: Expression, sense: Sense, rhs: Expression) -> ConstraintObject {
    let function = lhs.add(&rhs, -1.0);
    ConstraintObject {
        terms: function.terms,
        sense,
        rhs: -function.constant,
    }
}

fn isapprox(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= f64::EPSILON.sqrt() * a.abs().max(b.abs())
}

/// Port of `_is_constraint_equal` / `_is_constraint_equal_kernel`.
fn is_constraint_equal(left: &ConstraintObject, right: &ConstraintObject) -> bool {
    let result = left.terms.keys().eq(right.terms.keys())
        && left
            .terms
            .iter()
            .all(|(column, &value)| isapprox(value, right.terms[column]))
        && left.sense == right.sense
        && isapprox(left.rhs, right.rhs);
    if !result {
        eprintln!("LEFT  {left:?}\nRIGHT {right:?}");
    }
    result
}

/// Port of `_is_constraint_equal(expected_vec::Vector, observed_vec::Vector)`.
fn is_constraint_vec_equal(
    expected_vec: &[ConstraintObject],
    observed_vec: &[ConstraintObject],
) -> bool {
    if expected_vec.len() != observed_vec.len() {
        eprintln!(
            "Vector lengths differ: expected {}, observed {}",
            expected_vec.len(),
            observed_vec.len()
        );
        return false;
    }
    for (i, (expected, observed)) in expected_vec.iter().zip(observed_vec).enumerate() {
        if !is_constraint_equal(expected, observed) {
            eprintln!("Constraint {} differs", i + 1);
            return false;
        }
    }
    true
}

// --- Ports of the upstream internals called by the test items ---

#[derive(Clone, Copy)]
enum Aggregation {
    Mean,
    Minimum,
    Maximum,
}

fn aggregate(values: &[f64], aggregation: Aggregation) -> f64 {
    match aggregation {
        Aggregation::Mean => values.iter().sum::<f64>() / values.len() as f64,
        Aggregation::Minimum => values.iter().copied().fold(f64::INFINITY, f64::min),
        Aggregation::Maximum => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    }
}

/// Port of `TEM._profile_aggregate` over `energy_problem.profiles.rep_period`
/// (`inter_period == false`, key `(name, milestone_year, rep_period)`) or
/// `energy_problem.profiles.inter_period` (key `(name, milestone_year, scenario)`).
fn profile_aggregate(
    energy_problem: &EnergyProblem,
    inter_period: bool,
    (profile_name, milestone_year, period_key): (Option<&str>, i64, i64),
    (start, end): (i64, i64),
    aggregation: Aggregation,
    default_value: f64,
) -> f64 {
    let values: Vec<f64> = match profile_name {
        None => Vec::new(),
        Some(profile_name) => {
            let sql = if inter_period {
                "SELECT profiles.value
                 FROM profiles_timeframe AS profiles
                 INNER JOIN assets_timeframe_profiles AS atp
                     ON profiles.profile_name = atp.profile_name
                     AND profiles.milestone_year = atp.milestone_year
                 WHERE profiles.profile_name = ? AND profiles.milestone_year = ? AND atp.scenario = ?
                 ORDER BY profiles.period"
            } else {
                "SELECT value FROM profiles_rep_periods
                 WHERE profile_name = ? AND milestone_year = ? AND rep_period = ?
                 ORDER BY timestep"
            };
            let mut statement = energy_problem.connection.prepare(sql).unwrap();
            statement
                .query_map(
                    duckdb::params![profile_name, milestone_year, period_key],
                    |row| row.get(0),
                )
                .unwrap()
                .map(Result::unwrap)
                .collect()
        }
    };
    let length = usize::try_from(end - start + 1).unwrap();
    if values.is_empty() {
        return aggregate(&vec![default_value; length], aggregation);
    }
    aggregate(&values[index(start)..index(end) + 1], aggregation)
}

/// Row of `TEM._append_storage_level_intra_rep_period_bound_data_to_indices`.
struct IntraBoundRow {
    storage_level_id: i64,
    milestone_year: i64,
    rep_period: i64,
    time_block_start: i64,
    time_block_end: i64,
    max_storage_level_profile_name: Option<String>,
    min_storage_level_profile_name: Option<String>,
    avail_energy_capacity_id: i64,
}

/// Port of `TEM._append_storage_level_intra_rep_period_bound_data_to_indices`.
fn append_storage_level_intra_rep_period_bound_data_to_indices(
    connection: &Connection,
    table_name: &str,
) -> Vec<IntraBoundRow> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT
                cons.storage_level_id,
                cons.milestone_year::BIGINT,
                cons.rep_period::BIGINT,
                cons.time_block_start::BIGINT,
                cons.time_block_end::BIGINT,
                max_profile.profile_name AS max_storage_level_profile_name,
                min_profile.profile_name AS min_storage_level_profile_name,
                expr_avail.id AS avail_energy_capacity_id
            FROM cons_{table_name} AS cons
            LEFT JOIN expr_available_energy_capacity_aggregated_vintage_method AS expr_avail
                ON cons.asset = expr_avail.asset
                AND cons.milestone_year = expr_avail.milestone_year
            LEFT JOIN assets_profiles AS max_profile
                ON cons.asset = max_profile.asset
                AND cons.milestone_year = max_profile.commission_year
                AND max_profile.profile_type = 'max_storage_level'
            LEFT JOIN assets_profiles AS min_profile
                ON cons.asset = min_profile.asset
                AND cons.milestone_year = min_profile.commission_year
                AND min_profile.profile_type = 'min_storage_level'
            ORDER BY cons.id"
        ))
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(IntraBoundRow {
                storage_level_id: row.get(0)?,
                milestone_year: row.get(1)?,
                rep_period: row.get(2)?,
                time_block_start: row.get(3)?,
                time_block_end: row.get(4)?,
                max_storage_level_profile_name: row.get(5)?,
                min_storage_level_profile_name: row.get(6)?,
                avail_energy_capacity_id: row.get(7)?,
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Row of `TEM._append_storage_level_inter_period_bound_data_to_indices`.
struct InterBoundRow {
    id: i64,
    asset: String,
    milestone_year: i64,
    scenario: i64,
    period_block_start: i64,
    period_block_end: i64,
    storage_level_id: i64,
    previous_id: Option<i64>,
    cycle_id: Option<i64>,
    duration_period_block: i64,
    initial_storage_level: Option<f64>,
    max_storage_level_profile_name: Option<String>,
    min_storage_level_profile_name: Option<String>,
    avail_energy_capacity_id: i64,
}

/// Port of `TEM._append_storage_level_inter_period_bound_data_to_indices`.
fn append_storage_level_inter_period_bound_data_to_indices(
    connection: &Connection,
    table_name: &str,
) -> Vec<InterBoundRow> {
    let mut statement = connection
        .prepare(&format!(
            "WITH
                variable_neighbors AS (
                    SELECT
                        var.id,
                        LAG(var.id) OVER (
                            PARTITION BY var.asset, var.milestone_year, var.scenario
                            ORDER BY var.period_block_start
                        ) AS previous_id,
                        LAST_VALUE(var.id) OVER (
                            PARTITION BY var.asset, var.milestone_year, var.scenario
                            ORDER BY var.period_block_start
                            ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING
                        ) AS cycle_id
                    FROM var_storage_level_inter_period AS var
                ),
                durations AS (
                    SELECT
                        cons.id,
                        SUM(timeframe.num_timesteps) AS duration_period_block
                    FROM cons_{table_name} AS cons
                    LEFT JOIN timeframe_data AS timeframe
                        ON cons.milestone_year = timeframe.milestone_year
                        AND timeframe.period BETWEEN cons.period_block_start AND cons.period_block_end
                    GROUP BY cons.id
                )
            SELECT
                cons.id,
                cons.asset,
                cons.milestone_year::BIGINT,
                cons.scenario::BIGINT,
                cons.period_block_start::BIGINT,
                cons.period_block_end::BIGINT,
                cons.storage_level_id,
                variable_neighbors.previous_id,
                variable_neighbors.cycle_id,
                durations.duration_period_block::BIGINT,
                asset_milestone.initial_storage_level,
                max_profile.profile_name AS max_storage_level_profile_name,
                min_profile.profile_name AS min_storage_level_profile_name,
                expr_avail.id AS avail_energy_capacity_id
            FROM cons_{table_name} AS cons
            LEFT JOIN variable_neighbors ON cons.storage_level_id = variable_neighbors.id
            LEFT JOIN asset_commission
                ON cons.asset = asset_commission.asset
                AND cons.milestone_year = asset_commission.commission_year
            LEFT JOIN asset_milestone
                ON cons.asset = asset_milestone.asset
                AND cons.milestone_year = asset_milestone.milestone_year
            LEFT JOIN expr_available_energy_capacity_aggregated_vintage_method AS expr_avail
                ON cons.asset = expr_avail.asset
                AND cons.milestone_year = expr_avail.milestone_year
            LEFT JOIN assets_timeframe_profiles AS max_profile
                ON cons.asset = max_profile.asset
                AND cons.milestone_year = max_profile.milestone_year
                AND cons.scenario = max_profile.scenario
                AND max_profile.profile_type = 'max_storage_level'
            LEFT JOIN assets_timeframe_profiles AS min_profile
                ON cons.asset = min_profile.asset
                AND cons.milestone_year = min_profile.milestone_year
                AND cons.scenario = min_profile.scenario
                AND min_profile.profile_type = 'min_storage_level'
            LEFT JOIN durations ON cons.id = durations.id
            ORDER BY cons.id"
        ))
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(InterBoundRow {
                id: row.get(0)?,
                asset: row.get(1)?,
                milestone_year: row.get(2)?,
                scenario: row.get(3)?,
                period_block_start: row.get(4)?,
                period_block_end: row.get(5)?,
                storage_level_id: row.get(6)?,
                previous_id: row.get(7)?,
                cycle_id: row.get(8)?,
                duration_period_block: row.get(9)?,
                initial_storage_level: row.get(10)?,
                max_storage_level_profile_name: row.get(11)?,
                min_storage_level_profile_name: row.get(12)?,
                avail_energy_capacity_id: row.get(13)?,
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// `energy_problem.constraints[cons].expressions[expr_key]`, a port of
/// `add_expression_terms_inter_period_storage_constraints!` mapping the last
/// `rep_period_variable` of each representative period to the period blocks.
fn inter_period_storage_expressions(
    energy_problem: &EnergyProblem,
    cons_table: &str,
    rep_period_variable: &str,
) -> Vec<Expression> {
    let num_rows: i64 = energy_problem
        .connection
        .query_row(&format!("SELECT count(*) FROM {cons_table}"), [], |row| {
            row.get(0)
        })
        .unwrap();
    let mut expressions = vec![Expression::constant(0.0); usize::try_from(num_rows).unwrap()];
    let mut statement = energy_problem
        .connection
        .prepare(&format!(
            "WITH last_var_per_rep_period AS (
                 SELECT asset, milestone_year, rep_period, list_last(ARRAY_AGG(id ORDER BY id)) AS id
                 FROM {rep_period_variable}
                 GROUP BY asset, milestone_year, rep_period
             )
             SELECT cons.id, var.id, rpmap.weight
             FROM {cons_table} AS cons
             JOIN last_var_per_rep_period AS var
                 ON cons.asset = var.asset AND cons.milestone_year = var.milestone_year
             JOIN rep_periods_mapping AS rpmap
                 ON rpmap.milestone_year = cons.milestone_year
                 AND rpmap.scenario = cons.scenario
                 AND rpmap.rep_period = var.rep_period
                 AND rpmap.period BETWEEN cons.period_block_start AND cons.period_block_end
             WHERE rpmap.weight IS NOT NULL AND rpmap.weight <> 0
             ORDER BY cons.id, rpmap.period, var.rep_period"
        ))
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, f64>(2)?,
            ))
        })
        .unwrap();
    for row in rows {
        let (cons_id, var_id, weight) = row.unwrap();
        let expression = &mut expressions[index(cons_id)];
        *expression = std::mem::take(expression).add(
            &energy_problem.variable(rep_period_variable, var_id),
            weight,
        );
    }
    expressions
}

// --- Port of the `ConsStorageMinMaxLevelSetup` snippet ---

/// Port of `constraint_assets`.
fn constraint_assets(connection: &Connection, table_name: &str) -> BTreeSet<String> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT DISTINCT asset FROM cons_{table_name} ORDER BY asset"
        ))
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn set(assets: &[&str]) -> BTreeSet<String> {
    assets.iter().map(|asset| asset.to_string()).collect()
}

/// Port of `expected_rep_period_bounds`.
fn expected_rep_period_bounds(
    energy_problem: &EnergyProblem,
) -> (Vec<ConstraintObject>, Vec<ConstraintObject>) {
    let connection = &energy_problem.connection;
    let level = |id| energy_problem.variable("var_storage_level_intra_rep_period", id);

    let max_rows = append_storage_level_intra_rep_period_bound_data_to_indices(
        connection,
        "max_storage_level_intra_rep_period_limit",
    );
    let expected_max = max_rows
        .iter()
        .map(|row| {
            let profile = profile_aggregate(
                energy_problem,
                false,
                (
                    row.max_storage_level_profile_name.as_deref(),
                    row.milestone_year,
                    row.rep_period,
                ),
                (row.time_block_start, row.time_block_end),
                Aggregation::Mean,
                1.0,
            );
            build_constraint(
                level(row.storage_level_id),
                Sense::LessThan,
                energy_problem
                    .capacity(row.avail_energy_capacity_id)
                    .scale(profile),
            )
        })
        .collect();

    let min_rows = append_storage_level_intra_rep_period_bound_data_to_indices(
        connection,
        "min_storage_level_intra_rep_period_limit",
    );
    let expected_min = min_rows
        .iter()
        .map(|row| {
            let profile = profile_aggregate(
                energy_problem,
                false,
                (
                    row.min_storage_level_profile_name.as_deref(),
                    row.milestone_year,
                    row.rep_period,
                ),
                (row.time_block_start, row.time_block_end),
                Aggregation::Mean,
                0.0,
            );
            build_constraint(
                level(row.storage_level_id),
                Sense::GreaterThan,
                energy_problem
                    .capacity(row.avail_energy_capacity_id)
                    .scale(profile),
            )
        })
        .collect();
    (expected_max, expected_min)
}

#[test]
fn representative_period_storage_bounds_and_capacity_methods() {
    // assets: fixed (max 0.8, min 0.2), optimized (optimize_storage_capacity,
    // investable, max 0.7, min 0.1) and ratio (use_fixed_energy_to_power_ratio,
    // investable, max 0.9, min 0.3); all use_inter_period_constraints = false.
    let energy_problem = create_energy_problem(include_str!(
        "../fixtures/upstream-storage-tests/storage-min-max-rep-period-bounds.sql"
    ));

    let (expected_max, expected_min) = expected_rep_period_bounds(&energy_problem);
    assert!(is_constraint_vec_equal(
        &expected_max,
        &energy_problem.get_cons_object("max_storage_level_intra_rep_period_limit"),
    ));
    assert!(is_constraint_vec_equal(
        &expected_min,
        &energy_problem.get_cons_object("min_storage_level_intra_rep_period_limit"),
    ));
}

#[test]
fn storage_bound_modes_create_only_required_objects() {
    // assets: rep_positive (min 0.2), rep_zero (min 0), rep_missing (no
    // profiles), inter_positive (inter_period_only, min 0.2), inter_zero
    // (inter_period_only, min 0), conservative (inter_and_intra_rep_period,
    // min 0) and unbounded (bounds = "none").
    let energy_problem = create_energy_problem(include_str!(
        "../fixtures/upstream-storage-tests/storage-min-max-bound-modes.sql"
    ));
    let connection = &energy_problem.connection;

    assert_eq!(
        constraint_assets(connection, "max_storage_level_intra_rep_period_limit"),
        set(&["rep_missing", "rep_positive", "rep_zero"])
    );
    assert_eq!(
        constraint_assets(connection, "min_storage_level_intra_rep_period_limit"),
        set(&["rep_positive"])
    );
    assert_eq!(
        constraint_assets(connection, "max_storage_level_inter_period_limit"),
        set(&["conservative", "inter_positive", "inter_zero"])
    );
    assert_eq!(
        constraint_assets(connection, "min_storage_level_inter_period_limit"),
        set(&["conservative", "inter_positive"])
    );

    let increase = energy_problem.container("var_max_storage_level_increase_intra_rep_period");
    let decrease = energy_problem.container("var_max_storage_level_decrease_intra_rep_period");
    assert_eq!(increase.len(), 2);
    assert_eq!(decrease.len(), 2);
    let variables = &energy_problem.compiled.model.variables;
    assert!(increase
        .iter()
        .all(|&variable| variables[variable].lower == 0.0));
    assert!(decrease
        .iter()
        .all(|&variable| variables[variable].lower == 0.0));
    assert_eq!(
        energy_problem
            .model_rows("max_storage_level_increase_intra_rep_period_limit")
            .len(),
        4
    );
    assert_eq!(
        energy_problem
            .model_rows("max_storage_level_decrease_intra_rep_period_limit")
            .len(),
        4
    );
    assert_eq!(
        constraint_assets(connection, "balance_storage_inter_period"),
        set(&["conservative", "inter_positive", "inter_zero", "unbounded"])
    );
    assert_eq!(
        constraint_assets(connection, "accumulated_storage_intra_period"),
        set(&["conservative", "inter_positive", "inter_zero", "unbounded"])
    );
}

#[test]
fn inter_period_only_storage_bounds_preserve_equations_4a_and_4b() {
    // assets: simple_fixed (max 0.8, min 0.2), simple_optimized
    // (optimize_storage_capacity, investable, max 0.7, min 0.1) and
    // simple_ratio (use_fixed_energy_to_power_ratio, investable, max 0.9,
    // min 0.3); all inter_period_only.
    let energy_problem = create_energy_problem(include_str!(
        "../fixtures/upstream-storage-tests/storage-min-max-inter-period-only.sql"
    ));
    let connection = &energy_problem.connection;
    let level = |id| energy_problem.variable("var_storage_level_inter_period", id);

    let max_profiles = BTreeMap::from([
        ("simple_fixed", 0.8),
        ("simple_optimized", 0.7),
        ("simple_ratio", 0.9),
    ]);
    let max_rows = append_storage_level_inter_period_bound_data_to_indices(
        connection,
        "max_storage_level_inter_period_limit",
    );
    let expected_max: Vec<_> = max_rows
        .iter()
        .map(|row| {
            let profile = max_profiles[row.asset.as_str()];
            build_constraint(
                level(row.storage_level_id),
                Sense::LessThan,
                energy_problem
                    .capacity(row.avail_energy_capacity_id)
                    .scale(profile),
            )
        })
        .collect();
    let min_profiles = BTreeMap::from([
        ("simple_fixed", 0.2),
        ("simple_optimized", 0.1),
        ("simple_ratio", 0.3),
    ]);
    let min_rows = append_storage_level_inter_period_bound_data_to_indices(
        connection,
        "min_storage_level_inter_period_limit",
    );
    let expected_min: Vec<_> = min_rows
        .iter()
        .map(|row| {
            let profile = min_profiles[row.asset.as_str()];
            build_constraint(
                level(row.storage_level_id),
                Sense::GreaterThan,
                energy_problem
                    .capacity(row.avail_energy_capacity_id)
                    .scale(profile),
            )
        })
        .collect();

    assert!(is_constraint_vec_equal(
        &expected_max,
        &energy_problem.get_cons_object("max_storage_level_inter_period_limit"),
    ));
    assert!(is_constraint_vec_equal(
        &expected_min,
        &energy_problem.get_cons_object("min_storage_level_inter_period_limit"),
    ));
    assert!(energy_problem
        .container("var_max_storage_level_increase_intra_rep_period")
        .is_empty());
    assert!(energy_problem
        .model_rows("max_storage_level_increase_intra_rep_period_limit")
        .is_empty());
}

/// `previous_level` of the conservative inter-period bounds.
fn previous_level(energy_problem: &EnergyProblem, row: &InterBoundRow) -> Expression {
    let level = |id| energy_problem.variable("var_storage_level_inter_period", id);
    if row.period_block_start == 1 && row.initial_storage_level.is_some() {
        energy_problem
            .capacity(row.avail_energy_capacity_id)
            .scale(row.initial_storage_level.unwrap())
    } else if row.period_block_start > 1 {
        level(row.previous_id.unwrap())
    } else {
        level(row.cycle_id.unwrap())
    }
}

#[test]
fn conservative_storage_bounds_implement_equations_6a_to_6e() {
    // assets (all inter_and_intra_rep_period, storage_loss = 0.1): cyclic
    // (max 0.8, min 0), fixed_initial (initial_storage_level = 0.25,
    // optimize_storage_capacity, investable, max 0.7, min 0.2) and
    // fixed_ratio (use_fixed_energy_to_power_ratio, investable, max 0.6, min 0.3).
    let energy_problem = create_energy_problem(include_str!(
        "../fixtures/upstream-storage-tests/storage-min-max-conservative.sql"
    ));
    let connection = &energy_problem.connection;
    let accumulated =
        |id| energy_problem.variable("var_accumulated_storage_level_intra_rep_period", id);
    let increase =
        |id| energy_problem.variable("var_max_storage_level_increase_intra_rep_period", id);
    let decrease =
        |id| energy_problem.variable("var_max_storage_level_decrease_intra_rep_period", id);

    let rows: Vec<(i64, i64, i64)> = {
        let mut statement = connection
            .prepare(
                "SELECT accumulated_storage_level_id, max_storage_level_increase_id,
                        max_storage_level_decrease_id
                 FROM cons_storage_level_intra_rep_period_bounds ORDER BY id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let expected_increase: Vec<_> = rows
        .iter()
        .map(|&(accumulated_id, increase_id, _)| {
            build_constraint(
                accumulated(accumulated_id),
                Sense::LessThan,
                increase(increase_id),
            )
        })
        .collect();
    let expected_decrease: Vec<_> = rows
        .iter()
        .map(|&(accumulated_id, _, decrease_id)| {
            build_constraint(
                decrease(decrease_id).scale(-1.0),
                Sense::LessThan,
                accumulated(accumulated_id),
            )
        })
        .collect();
    assert!(is_constraint_vec_equal(
        &expected_increase,
        &energy_problem.get_cons_object("max_storage_level_increase_intra_rep_period_limit"),
    ));
    assert!(is_constraint_vec_equal(
        &expected_decrease,
        &energy_problem.get_cons_object("max_storage_level_decrease_intra_rep_period_limit"),
    ));

    let max_increase = inter_period_storage_expressions(
        &energy_problem,
        "cons_max_storage_level_inter_period_limit",
        "var_max_storage_level_increase_intra_rep_period",
    );
    let max_rows = append_storage_level_inter_period_bound_data_to_indices(
        connection,
        "max_storage_level_inter_period_limit",
    );
    let max_profiles = BTreeMap::from([
        ("cyclic", 0.8),
        ("fixed_initial", 0.7),
        ("fixed_ratio", 0.6),
    ]);
    let expected_max: Vec<_> = max_rows
        .iter()
        .map(|row| {
            let profile = max_profiles[row.asset.as_str()];
            build_constraint(
                previous_level(&energy_problem, row)
                    .scale(0.9)
                    .add(&max_increase[index(row.id)], 1.0),
                Sense::LessThan,
                energy_problem
                    .capacity(row.avail_energy_capacity_id)
                    .scale(profile),
            )
        })
        .collect();

    let max_decrease = inter_period_storage_expressions(
        &energy_problem,
        "cons_min_storage_level_inter_period_limit",
        "var_max_storage_level_decrease_intra_rep_period",
    );
    let min_rows = append_storage_level_inter_period_bound_data_to_indices(
        connection,
        "min_storage_level_inter_period_limit",
    );
    let min_profiles = BTreeMap::from([
        ("cyclic", 0.0),
        ("fixed_initial", 0.2),
        ("fixed_ratio", 0.3),
    ]);
    let expected_min: Vec<_> = min_rows
        .iter()
        .map(|row| {
            let profile = min_profiles[row.asset.as_str()];
            let loss = 0.9_f64.powi(i32::try_from(row.duration_period_block).unwrap());
            build_constraint(
                previous_level(&energy_problem, row)
                    .scale(loss)
                    .add(&max_decrease[index(row.id)], -1.0),
                Sense::GreaterThan,
                energy_problem
                    .capacity(row.avail_energy_capacity_id)
                    .scale(profile),
            )
        })
        .collect();
    assert!(is_constraint_vec_equal(
        &expected_max,
        &energy_problem.get_cons_object("max_storage_level_inter_period_limit"),
    ));
    assert!(is_constraint_vec_equal(
        &expected_min,
        &energy_problem.get_cons_object("min_storage_level_inter_period_limit"),
    ));
}

#[test]
fn conservative_bounds_aggregate_multi_period_timeframe_blocks() {
    // asset block_storage: inter_and_intra_rep_period, timeframe_partition = 2,
    // inflows 0.1:0.1:0.8, max [0.9, 0.8, 0.7, 0.6, 0.8, 0.7, 0.6, 0.5],
    // min [0.1, 0.2, 0.3, 0.4, 0.2, 0.3, 0.4, 0.5], storage_loss = 0.1;
    // num_timesteps = 2, num_rep_periods = 2.
    let energy_problem = create_energy_problem(include_str!(
        "../fixtures/upstream-storage-tests/storage-min-max-multi-period-blocks.sql"
    ));
    let connection = &energy_problem.connection;
    let level = |id| energy_problem.variable("var_storage_level_inter_period", id);

    let max_increase = inter_period_storage_expressions(
        &energy_problem,
        "cons_max_storage_level_inter_period_limit",
        "var_max_storage_level_increase_intra_rep_period",
    );
    let max_rows = append_storage_level_inter_period_bound_data_to_indices(
        connection,
        "max_storage_level_inter_period_limit",
    );
    assert_eq!(
        max_rows
            .iter()
            .map(|row| (row.period_block_start, row.period_block_end))
            .collect::<Vec<_>>(),
        [(1, 2), (3, 4)]
    );
    assert!(max_rows.iter().all(|row| row.duration_period_block == 4));
    assert!(max_increase
        .iter()
        .all(|expression| expression.terms.values().sum::<f64>() == 2.0));
    let expected_max: Vec<_> = max_rows
        .iter()
        .map(|row| {
            let previous = if row.period_block_start == 1 {
                level(row.cycle_id.unwrap())
            } else {
                level(row.previous_id.unwrap())
            };
            let profile = profile_aggregate(
                &energy_problem,
                true,
                (
                    row.max_storage_level_profile_name.as_deref(),
                    row.milestone_year,
                    row.scenario,
                ),
                (row.period_block_start, row.period_block_end),
                Aggregation::Minimum,
                1.0,
            );
            build_constraint(
                previous.scale(0.9).add(&max_increase[index(row.id)], 1.0),
                Sense::LessThan,
                energy_problem
                    .capacity(row.avail_energy_capacity_id)
                    .scale(profile),
            )
        })
        .collect();

    let max_decrease = inter_period_storage_expressions(
        &energy_problem,
        "cons_min_storage_level_inter_period_limit",
        "var_max_storage_level_decrease_intra_rep_period",
    );
    let min_rows = append_storage_level_inter_period_bound_data_to_indices(
        connection,
        "min_storage_level_inter_period_limit",
    );
    assert!(max_decrease
        .iter()
        .all(|expression| expression.terms.values().sum::<f64>() == 2.0));
    let expected_min: Vec<_> = min_rows
        .iter()
        .map(|row| {
            let previous = if row.period_block_start == 1 {
                level(row.cycle_id.unwrap())
            } else {
                level(row.previous_id.unwrap())
            };
            let profile = profile_aggregate(
                &energy_problem,
                true,
                (
                    row.min_storage_level_profile_name.as_deref(),
                    row.milestone_year,
                    row.scenario,
                ),
                (row.period_block_start, row.period_block_end),
                Aggregation::Maximum,
                0.0,
            );
            let loss = 0.9_f64.powi(i32::try_from(row.duration_period_block).unwrap());
            build_constraint(
                previous.scale(loss).add(&max_decrease[index(row.id)], -1.0),
                Sense::GreaterThan,
                energy_problem
                    .capacity(row.avail_energy_capacity_id)
                    .scale(profile),
            )
        })
        .collect();

    assert!(is_constraint_vec_equal(
        &expected_max,
        &energy_problem.get_cons_object("max_storage_level_inter_period_limit"),
    ));
    assert!(is_constraint_vec_equal(
        &expected_min,
        &energy_problem.get_cons_object("min_storage_level_inter_period_limit"),
    ));
}
