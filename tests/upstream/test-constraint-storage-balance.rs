//! Port of upstream `test/test-constraint-storage-balance.jl`.
//!
//! Upstream builds the inputs with TulipaBuilder and TulipaClustering
//! (`create_storage_balance_problem`). Neither exists in Rust, so the
//! resulting input tables (everything before `populate_with_defaults!`) are
//! snapshotted by `tests/reference/storage-balance-min-max-inflows-inputs.jl`
//! into `tests/fixtures/upstream-storage-tests/storage-balance-*.sql`.

use std::collections::BTreeMap;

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
    /// `energy_problem.variables[name].container[id]`
    fn variable(&self, table_name: &str, id: i64) -> Expression {
        let table = self
            .compiled
            .variable_tables
            .iter()
            .find(|table| table.table_name == table_name)
            .unwrap();
        Expression::variable(table.variables[usize::try_from(id - 1).unwrap()].0)
    }

    /// `_get_cons_object(energy_problem.model, name)`
    fn get_cons_object(&self, name: &str) -> Vec<ConstraintObject> {
        let attachment = self
            .compiled
            .constraint_attachments
            .iter()
            .find(|attachment| attachment.name == name)
            .unwrap();
        attachment
            .rows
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

    fn query_i64(&self, sql: &str) -> Vec<Vec<i64>> {
        let mut statement = self.connection.prepare(sql).unwrap();
        let mut rows = statement.query([]).unwrap();
        let mut result = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            let width = row.as_ref().column_count();
            result.push((0..width).map(|i| row.get::<_, i64>(i).unwrap()).collect());
        }
        result
    }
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
    let same_keys = left.terms.keys().eq(right.terms.keys());
    let result = same_keys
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

/// Port of `_verify_constraint_using_id`.
fn verify_constraint_using_id(
    energy_problem: &EnergyProblem,
    cons_name: &str,
    id: i64,
    expected_cons: &ConstraintObject,
) -> bool {
    let observed_cons =
        &energy_problem.get_cons_object(cons_name)[usize::try_from(id - 1).unwrap()];
    is_constraint_equal(expected_cons, observed_cons)
}

// --- Port of the `StorageSetup` snippet ---

struct StorageConfig {
    inflows: f64,
    #[allow(dead_code)]
    use_inter_period_constraints: bool,
    #[allow(dead_code)]
    initial_units: f64,
    initial_storage_units: f64,
    charging_efficiency: f64,
    discharging_efficiency: f64,
    initial_storage_level: f64,
    #[allow(dead_code)]
    capacity: f64,
    capacity_storage_energy: f64,
}

/// `STORAGE_CONFIGS[name]`
fn storage_config(name: &str) -> StorageConfig {
    match name {
        "seasonal_storage" => StorageConfig {
            inflows: 10.0,
            use_inter_period_constraints: true,
            initial_units: 1.0,
            initial_storage_units: 1.0,
            charging_efficiency: 0.85,
            discharging_efficiency: 0.8,
            initial_storage_level: 0.5,
            capacity: 1.0,
            capacity_storage_energy: 168.0,
        },
        "non_seasonal_storage" => StorageConfig {
            inflows: 3.5,
            use_inter_period_constraints: false,
            initial_units: 1.0,
            initial_storage_units: 1.0,
            charging_efficiency: 0.9,
            discharging_efficiency: 0.95,
            initial_storage_level: 0.25,
            capacity: 1.0,
            capacity_storage_energy: 4.0,
        },
        _ => panic!("unknown storage config {name}"),
    }
}

type FlowIds = BTreeMap<(i64, i64), Vec<i64>>;

/// Port of `get_flow_ids`.
fn get_flow_ids(
    energy_problem: &EnergyProblem,
    storage_asset: &str,
    num_rps: i64,
    num_timesteps: i64,
) -> (FlowIds, FlowIds) {
    let mut incoming = FlowIds::new();
    let mut outgoing = FlowIds::new();
    for rp in 1..=num_rps {
        for tb in 1..=num_timesteps {
            incoming.insert((rp, tb), Vec::new());
            outgoing.insert((rp, tb), Vec::new());
        }
    }
    for (column, ids) in [("to_asset", &mut incoming), ("from_asset", &mut outgoing)] {
        for row in energy_problem.query_i64(&format!(
            "SELECT id, rep_period::BIGINT, time_block_start::BIGINT
             FROM var_flow
             WHERE {column} = '{storage_asset}'
             ORDER BY rep_period, time_block_start"
        )) {
            ids.get_mut(&(row[1], row[2])).unwrap().push(row[0]);
        }
    }
    (incoming, outgoing)
}

/// Port of `get_storage_ids`.
fn get_storage_ids(
    energy_problem: &EnergyProblem,
    storage_asset: &str,
) -> BTreeMap<(i64, i64), i64> {
    energy_problem
        .query_i64(&format!(
            "SELECT id, scenario::BIGINT, period_block_start::BIGINT
             FROM var_storage_level_inter_period
             WHERE asset = '{storage_asset}'
             ORDER BY scenario, period_block_start"
        ))
        .into_iter()
        .map(|row| ((row[1], row[2]), row[0]))
        .collect()
}

/// `profiles_rep_periods` rows `(rep_period, timestep, value)`.
type Profiles = Vec<(i64, i64, f64)>;

/// Port of `get_inflow_value`.
fn get_inflow_value(profiles_rep_periods: &Profiles, rp: i64, tb: i64) -> f64 {
    profiles_rep_periods
        .iter()
        .find(|&&(rep_period, timestep, _)| rep_period == rp && timestep == tb)
        .map_or(0.0, |&(_, _, value)| value)
}

/// Port of `compute_flow_terms`.
fn compute_flow_terms(
    energy_problem: &EnergyProblem,
    flow_ids: &[i64],
    efficiency: f64,
) -> Expression {
    if flow_ids.is_empty() {
        return Expression::constant(0.0);
    }
    flow_ids.iter().fold(Expression::constant(0.0), |sum, &id| {
        sum.add(&energy_problem.variable("var_flow", id), efficiency)
    })
}

// `compute_expected_terms_seasonal_storage` is defined upstream but not used by
// any test item, so it is not ported.

/// Port of `compute_expected_terms_non_seasonal_storage`.
fn compute_expected_terms_non_seasonal_storage(
    energy_problem: &EnergyProblem,
    incoming_flow_ids: &FlowIds,
    outgoing_flow_ids: &FlowIds,
    profiles_rep_periods: &Profiles,
    rp: i64,
    tb: i64,
    config: &StorageConfig,
) -> (Expression, Expression, f64) {
    let discharge_efficiency_inv = 1.0 / config.discharging_efficiency;
    let incoming_expr = compute_flow_terms(
        energy_problem,
        &incoming_flow_ids[&(rp, tb)],
        config.charging_efficiency,
    );
    let outgoing_expr = compute_flow_terms(
        energy_problem,
        &outgoing_flow_ids[&(rp, tb)],
        discharge_efficiency_inv,
    );
    let profile_value = get_inflow_value(profiles_rep_periods, rp, tb);
    let total_inflows = profile_value * config.inflows;
    (incoming_expr, outgoing_expr, total_inflows)
}

/// Port of `setup_test_problem`; `input_sql` is the snapshot of
/// `create_storage_balance_problem(; inflows_profile, num_timesteps, num_rps)`.
fn setup_test_problem(
    input_sql: &str,
    storage_asset: &str,
    num_timesteps: i64,
    num_rps: i64,
) -> (EnergyProblem, Profiles, FlowIds, FlowIds) {
    let energy_problem = create_energy_problem(input_sql);
    let profiles = {
        let mut statement = energy_problem
            .connection
            .prepare(
                "SELECT rep_period::BIGINT, timestep::BIGINT, value
                 FROM profiles_rep_periods
                 WHERE contains(profile_name, ?)",
            )
            .unwrap();
        statement
            .query_map([storage_asset], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let (incoming_flow_ids, outgoing_flow_ids) =
        get_flow_ids(&energy_problem, storage_asset, num_rps, num_timesteps);
    (
        energy_problem,
        profiles,
        incoming_flow_ids,
        outgoing_flow_ids,
    )
}

/// `energy_problem.constraints[cons].expressions[:accumulated_intra_period]`,
/// a port of `add_expression_terms_inter_period_storage_constraints!`.
fn accumulated_intra_period_expressions(
    energy_problem: &EnergyProblem,
    cons_table: &str,
) -> Vec<Expression> {
    let num_rows = energy_problem.query_i64(&format!("SELECT count(*) FROM {cons_table}"))[0][0];
    let mut expressions = vec![Expression::constant(0.0); usize::try_from(num_rows).unwrap()];
    let mut statement = energy_problem
        .connection
        .prepare(&format!(
            "WITH last_var_per_rep_period AS (
                 SELECT asset, milestone_year, rep_period, list_last(ARRAY_AGG(id ORDER BY id)) AS id
                 FROM var_accumulated_storage_level_intra_rep_period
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
        let expression = &mut expressions[usize::try_from(cons_id - 1).unwrap()];
        *expression = std::mem::take(expression).add(
            &energy_problem.variable("var_accumulated_storage_level_intra_rep_period", var_id),
            weight,
        );
    }
    expressions
}

#[test]
fn test_non_seasonal_storage_balance_constraints() {
    // Non-seasonal storage (intra-day/week) only depends on representative periods,
    // not on scenarios, so we test with a single scenario.
    let storage_asset = "non_seasonal_storage";
    let config = storage_config(storage_asset);
    // inflows_profile = Dict((storage_asset, 2030, 1) => [1.0, 5.5, 10.0, 2.5])
    let num_timesteps = 2;
    let num_rps = 2;

    let (energy_problem, profiles, incoming_flow_ids, outgoing_flow_ids) = setup_test_problem(
        include_str!("../fixtures/upstream-storage-tests/storage-balance-non-seasonal.sql"),
        storage_asset,
        num_timesteps,
        num_rps,
    );

    let cons_name = "balance_storage_rep_period";
    let constraint_data = energy_problem.query_i64(&format!(
        "SELECT id, rep_period::BIGINT, time_block_start::BIGINT
         FROM cons_{cons_name}
         WHERE asset = '{storage_asset}'
         ORDER BY rep_period, time_block_start"
    ));
    let num_constraints = constraint_data.len() as i64;
    assert_eq!(num_constraints, num_rps * num_timesteps);

    for row in constraint_data {
        let (id, rp, tb) = (row[0], row[1], row[2]);
        let (incoming_expr, outgoing_expr, total_inflows) =
            compute_expected_terms_non_seasonal_storage(
                &energy_problem,
                &incoming_flow_ids,
                &outgoing_flow_ids,
                &profiles,
                rp,
                tb,
                &config,
            );
        let storage_level = |id| energy_problem.variable("var_storage_level_intra_rep_period", id);
        let expected_cons = if tb == 1 {
            // First time block: balance includes initial storage level
            let initial_storage_level_in_energy = config.initial_storage_level
                * config.initial_storage_units
                * config.capacity_storage_energy;
            build_constraint(
                storage_level(id)
                    .add(&incoming_expr, -1.0)
                    .add(&outgoing_expr, 1.0),
                Sense::EqualTo,
                Expression::constant(total_inflows + initial_storage_level_in_energy),
            )
        } else {
            // Subsequent time blocks: balance against previous time block
            build_constraint(
                storage_level(id)
                    .add(&storage_level(id - 1), -1.0)
                    .add(&incoming_expr, -1.0)
                    .add(&outgoing_expr, 1.0),
                Sense::EqualTo,
                Expression::constant(total_inflows),
            )
        };
        assert!(verify_constraint_using_id(
            &energy_problem,
            cons_name,
            id,
            &expected_cons
        ));
    }
}

#[test]
fn test_accumulated_storage_intra_period_for_seasonal_storage() {
    // accumulated storage intra period only exists for seasonal storage
    // and only depends on representative periods, not on scenarios.
    let storage_asset = "seasonal_storage";
    let config = storage_config(storage_asset);
    // inflows_profile = Dict((storage_asset, 2030, 1) => [1.0, 5.5, 10.0, 2.5])
    let num_timesteps = 2;
    let num_rps = 2;

    let (energy_problem, profiles, incoming_flow_ids, outgoing_flow_ids) = setup_test_problem(
        include_str!("../fixtures/upstream-storage-tests/storage-balance-accumulated.sql"),
        storage_asset,
        num_timesteps,
        num_rps,
    );

    let cons_name = "accumulated_storage_intra_period";
    let constraint_data = energy_problem.query_i64(&format!(
        "SELECT id, rep_period::BIGINT, time_block_start::BIGINT
         FROM cons_{cons_name}
         WHERE asset = '{storage_asset}'
         ORDER BY rep_period, time_block_start"
    ));
    let num_constraints = constraint_data.len() as i64;
    assert_eq!(num_constraints, num_rps * num_timesteps);

    for row in constraint_data {
        let (id, rp, tb) = (row[0], row[1], row[2]);
        let (incoming_expr, outgoing_expr, total_inflows) =
            compute_expected_terms_non_seasonal_storage(
                &energy_problem,
                &incoming_flow_ids,
                &outgoing_flow_ids,
                &profiles,
                rp,
                tb,
                &config,
            );
        let accumulated_storage_level =
            |id| energy_problem.variable("var_accumulated_storage_level_intra_rep_period", id);
        let expected_cons = if tb == 1 {
            build_constraint(
                accumulated_storage_level(id)
                    .add(&incoming_expr, -1.0)
                    .add(&outgoing_expr, 1.0),
                Sense::EqualTo,
                Expression::constant(total_inflows),
            )
        } else {
            build_constraint(
                accumulated_storage_level(id)
                    .add(&accumulated_storage_level(id - 1), -1.0)
                    .add(&incoming_expr, -1.0)
                    .add(&outgoing_expr, 1.0),
                Sense::EqualTo,
                Expression::constant(total_inflows),
            )
        };
        assert!(verify_constraint_using_id(
            &energy_problem,
            cons_name,
            id,
            &expected_cons
        ));
    }
}

#[test]
fn test_seasonal_storage_balance_constraints_single_scenario() {
    // Seasonal storage aggregates across representative periods using weights.
    let storage_asset = "seasonal_storage";
    let config = storage_config(storage_asset);
    // inflows_profile = Dict((storage_asset, 2030, 1) => [1.0, 5.5, 10.0])
    let periods = 1..=3;
    let num_timesteps = 1;
    let num_rps = 2;

    let (energy_problem, _profiles, _incoming_flow_ids, _outgoing_flow_ids) = setup_test_problem(
        include_str!(
            "../fixtures/upstream-storage-tests/storage-balance-seasonal-single-scenario.sql"
        ),
        storage_asset,
        num_timesteps,
        num_rps,
    );

    let cons_name = "balance_storage_inter_period";
    let accumulated_intra_period_expr =
        accumulated_intra_period_expressions(&energy_problem, &format!("cons_{cons_name}"));
    let constraint_rows: Vec<(i64, i64, Option<f64>)> = {
        let mut statement = energy_problem
            .connection
            .prepare(&format!(
                "SELECT
                     c.id,
                     c.period_block_start::BIGINT,
                     am.initial_storage_level
                 FROM cons_{cons_name} AS c
                 INNER JOIN asset_milestone AS am
                     ON am.asset = c.asset
                     AND am.milestone_year = c.milestone_year
                 WHERE c.asset = '{storage_asset}'
                 ORDER BY c.period_block_start"
            ))
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let num_constraints = constraint_rows.len();
    assert_eq!(num_constraints, periods.count());

    for (constraint_id, period, initial_storage_level) in constraint_rows {
        let computed_storage_loss_coef = 1.0;
        let accumulated_expr =
            &accumulated_intra_period_expr[usize::try_from(constraint_id - 1).unwrap()];
        let storage_level = |id| energy_problem.variable("var_storage_level_inter_period", id);
        let expected_cons = if period == 1 {
            let initial_storage_level_in_energy = initial_storage_level.unwrap()
                * config.initial_storage_units
                * config.capacity_storage_energy;
            build_constraint(
                storage_level(constraint_id),
                Sense::EqualTo,
                Expression::constant(computed_storage_loss_coef * initial_storage_level_in_energy)
                    .add(accumulated_expr, 1.0),
            )
        } else {
            build_constraint(
                storage_level(constraint_id),
                Sense::EqualTo,
                Expression::default()
                    .add(
                        &storage_level(constraint_id - 1),
                        computed_storage_loss_coef,
                    )
                    .add(accumulated_expr, 1.0),
            )
        };
        assert!(verify_constraint_using_id(
            &energy_problem,
            cons_name,
            constraint_id,
            &expected_cons
        ));
    }
}

#[test]
fn test_seasonal_storage_balance_constraints_two_scenarios() {
    // Seasonal storage aggregates across representative periods using weights.
    // This test uses two scenarios.
    let storage_asset = "seasonal_storage";
    let config = storage_config(storage_asset);
    // inflows_profile = Dict(
    //     (storage_asset, 2030, 1) => [1.0, 5.5, 10.0],  # Scenario 1
    //     (storage_asset, 2030, 2) => [10.0, 5.5, 1.0],  # Scenario 2
    // )
    let periods = 1..=3;
    let scenarios = 1..=2;
    let num_timesteps = 1;
    let num_rps = 2;

    let (energy_problem, _profiles, _incoming_flow_ids, _outgoing_flow_ids) = setup_test_problem(
        include_str!(
            "../fixtures/upstream-storage-tests/storage-balance-seasonal-two-scenarios.sql"
        ),
        storage_asset,
        num_timesteps,
        num_rps,
    );

    let cons_name = "balance_storage_inter_period";
    let accumulated_intra_period_expr =
        accumulated_intra_period_expressions(&energy_problem, &format!("cons_{cons_name}"));
    let storage_level_ids = get_storage_ids(&energy_problem, storage_asset);

    let constraint_rows: Vec<(i64, i64, i64, Option<f64>)> = {
        let mut statement = energy_problem
            .connection
            .prepare(&format!(
                "SELECT
                     c.id,
                     c.scenario::BIGINT,
                     c.period_block_start::BIGINT,
                     am.initial_storage_level
                 FROM cons_{cons_name} AS c
                 INNER JOIN asset_milestone AS am
                     ON am.asset = c.asset
                     AND am.milestone_year = c.milestone_year
                 WHERE c.asset = '{storage_asset}'
                 ORDER BY c.scenario, c.period_block_start"
            ))
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let num_constraints = constraint_rows.len();
    assert_eq!(num_constraints, periods.count() * scenarios.count());

    for (current_storage_id, scenario, period, initial_storage_level) in constraint_rows {
        let computed_storage_loss_coef = 1.0;
        let accumulated_expr =
            &accumulated_intra_period_expr[usize::try_from(current_storage_id - 1).unwrap()];
        let storage_level = |id| energy_problem.variable("var_storage_level_inter_period", id);
        let expected_cons = if period == 1 {
            let initial_storage_level_in_energy = initial_storage_level.unwrap()
                * config.initial_storage_units
                * config.capacity_storage_energy;
            build_constraint(
                storage_level(current_storage_id),
                Sense::EqualTo,
                Expression::constant(computed_storage_loss_coef * initial_storage_level_in_energy)
                    .add(accumulated_expr, 1.0),
            )
        } else {
            let previous_storage_id = storage_level_ids[&(scenario, period - 1)];
            build_constraint(
                storage_level(current_storage_id),
                Sense::EqualTo,
                Expression::default()
                    .add(
                        &storage_level(previous_storage_id),
                        computed_storage_loss_coef,
                    )
                    .add(accumulated_expr, 1.0),
            )
        };
        assert!(verify_constraint_using_id(
            &energy_problem,
            cons_name,
            current_storage_id,
            &expected_cons
        ));
    }
}
