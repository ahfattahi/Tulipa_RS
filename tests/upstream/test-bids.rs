//! Port of upstream `test/test-bids.jl`.
//!
//! Upstream builds the base problem with TulipaBuilder.jl and
//! `TulipaClustering.dummy_cluster!`; neither has a Rust port, so
//! `create_problem` creates the tables those calls produce (same rows,
//! columns and types; columns left missing are filled by
//! `populate_with_defaults`, as upstream).
#![cfg(feature = "highs-solver")]

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use crate::utils::highs::{objective_value, run_default_scenario, solver};
use crate::utils::{
    build_constraint, connect, get_cons_object, is_constraint_equal, variable_container, Set,
};
use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};
use tulipa_energy_model::data_preparation::populate_with_defaults;
use tulipa_energy_model::matrix::{Constraint, SparseModel, VariableId};
use tulipa_energy_model::solve_model::{
    fixed_integer_duals, save_solution, SolveResult, Solver, TerminationStatus,
};

// ---------------------------------------------------------------------------
// @testsnippet BidsSetup
// ---------------------------------------------------------------------------

fn insert_into(connection: &Connection, table: &str, what: &str) {
    connection
        .execute_batch(&format!("INSERT INTO {table} BY NAME ({what})"))
        .unwrap();
}

fn insert_into_from(connection: &Connection, table: &str, columns: &str, from: &str) {
    insert_into(connection, table, &format!("SELECT {columns} FROM {from}"));
}

fn from_bids_insert_into(connection: &Connection, table: &str, columns: &str) {
    insert_into_from(connection, table, columns, "bids");
}

#[derive(Clone, Debug)]
struct BidBlock {
    customer: &'static str,
    exclusive_group: i64,
    profile_block: i64,
    timestep: RangeInclusive<i64>,
    quantity: Vec<f64>,
    price: f64,
    curtailment_minimum: f64,
}

fn bid_blocks() -> Vec<BidBlock> {
    vec![
        BidBlock {
            customer: "A",
            exclusive_group: 1,
            profile_block: 1,
            timestep: 6..=6,
            quantity: vec![10.0], // 0, 0, 10, ....
            price: 500.0,
            curtailment_minimum: 1.0,
        },
        BidBlock {
            customer: "A",
            exclusive_group: 2,
            profile_block: 1,
            timestep: 4..=5,
            quantity: vec![70.0, 30.0], // 70, 30, 0, ....
            price: 2.5,
            curtailment_minimum: 1.0,
        },
        BidBlock {
            customer: "A",
            exclusive_group: 2,
            profile_block: 2,
            timestep: 4..=5,
            quantity: vec![60.0, 20.0], // 60, 20, 0, ...
            price: 1.5,
            curtailment_minimum: 0.8,
        },
        BidBlock {
            customer: "B",
            exclusive_group: 1,
            profile_block: 1,
            timestep: 4..=10,
            // (1:7) .* (7:-1:1) = 7, 12, 15, 16, 15, 12, 7
            quantity: (1..=7).map(|i| f64::from(i * (8 - i))).collect(),
            price: 0.001,
            curtailment_minimum: 1.0,
        },
    ]
}

fn maximum(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

/// `create_problem(; capacity, operational_cost)`.
///
/// Creates a simple problem with one `producer` named "Generator", one
/// `consumer` named "Bid Manager" and a flow between them. The producer has
/// the given capacity and `initial_units = 1`; the consumer has
/// `peak_demand = 0`. A zero demand profile defines a milestone year with
/// 12 timesteps. The problem is "dummy clustered" and populated with defaults.
fn create_problem(capacity: f64, operational_cost: f64) -> Connection {
    let connection = connect();
    // TulipaBuilder: add_asset!, add_flow!, attach_profile!, create_connection
    connection
        .execute_batch(&format!(
            "CREATE TABLE asset (asset VARCHAR, capacity DOUBLE, type VARCHAR);
             INSERT INTO asset VALUES ('Generator', {capacity}, 'producer'), ('Bid Manager', 0.0, 'consumer');
             CREATE TABLE asset_both (asset VARCHAR, commission_year INTEGER, initial_units DOUBLE, milestone_year INTEGER);
             INSERT INTO asset_both VALUES ('Generator', 2030, 1.0, 2030), ('Bid Manager', 2030, 0.0, 2030);
             CREATE TABLE asset_commission (asset VARCHAR, commission_year INTEGER);
             INSERT INTO asset_commission VALUES ('Generator', 2030), ('Bid Manager', 2030);
             CREATE TABLE asset_milestone (asset VARCHAR, milestone_year INTEGER, peak_demand DOUBLE);
             INSERT INTO asset_milestone VALUES ('Generator', 2030, 0.0), ('Bid Manager', 2030, 0.0);
             CREATE TABLE assets_profiles (asset VARCHAR, commission_year BIGINT, profile_name VARCHAR, profile_type VARCHAR);
             INSERT INTO assets_profiles VALUES ('Bid Manager', 2030, 'Bid Manager-demand-2030', 'demand');
             CREATE TABLE flow (from_asset VARCHAR, to_asset VARCHAR);
             INSERT INTO flow VALUES ('Generator', 'Bid Manager');
             CREATE TABLE flow_both (from_asset VARCHAR, to_asset VARCHAR, commission_year INTEGER, milestone_year INTEGER);
             CREATE TABLE flow_commission (commission_year INTEGER, from_asset VARCHAR, to_asset VARCHAR);
             INSERT INTO flow_commission VALUES (2030, 'Generator', 'Bid Manager');
             CREATE TABLE flow_milestone (from_asset VARCHAR, milestone_year INTEGER, operational_cost DOUBLE, to_asset VARCHAR);
             INSERT INTO flow_milestone VALUES ('Generator', 2030, {operational_cost}, 'Bid Manager');
             CREATE TABLE profiles AS
               SELECT 'Bid Manager-demand-2030' AS profile_name, 2030::BIGINT AS milestone_year,
                      1::BIGINT AS scenario, t::BIGINT AS timestep, 0.0::DOUBLE AS value
               FROM range(1, 13) r(t);"
        ))
        .unwrap();
    // TulipaClustering.dummy_cluster!(connection; layout = ProfilesTableLayout(; year = :milestone_year))
    connection
        .execute_batch(
            "CREATE TABLE profiles_rep_periods AS
               SELECT 1::BIGINT AS rep_period, timestep, profile_name, milestone_year, scenario, value
               FROM profiles ORDER BY timestep;
             CREATE TABLE rep_periods_data AS
               SELECT 2030::BIGINT AS milestone_year, 1::BIGINT AS rep_period,
                      12::BIGINT AS num_timesteps, 1.0::DOUBLE AS resolution;
             CREATE TABLE rep_periods_mapping AS
               SELECT 2030::BIGINT AS milestone_year, 1::BIGINT AS period,
                      1::BIGINT AS rep_period, 1.0::DOUBLE AS weight;
             CREATE TABLE timeframe_data AS
               SELECT 2030::BIGINT AS milestone_year, 1::BIGINT AS period, 12::BIGINT AS num_timesteps;",
        )
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    connection
}

/// `create_bids_tables!(connection, bids)`.
///
/// Each bid has a (customer, exclusive_group, profile_block) identifier; under
/// the same (customer, exclusive_group) at most one profile_block is selected.
/// The `bids` table has an entry per bid block and `bids_profiles` the
/// normalised quantities per timestep.
fn create_bids_tables(connection: &Connection, bids: &[BidBlock]) {
    let lookup: BTreeMap<(&str, i64, i64), usize> = bids
        .iter()
        .enumerate()
        .map(|(index, bid)| {
            (
                (bid.customer, bid.exclusive_group, bid.profile_block),
                index + 1,
            )
        })
        .collect();
    connection
        .execute_batch(
            "CREATE TABLE bids (bid_id BIGINT, asset VARCHAR, customer VARCHAR, exclusive_group BIGINT,
                                profile_block BIGINT, price DOUBLE, curtailment_minimum DOUBLE, peak_demand BIGINT);
             CREATE TABLE bids_profiles (bid_id BIGINT, profile_name VARCHAR, timestep BIGINT, quantity DOUBLE);",
        )
        .unwrap();
    for bid in bids {
        let bid_id = lookup[&(bid.customer, bid.exclusive_group, bid.profile_block)];
        let peak_demand = maximum(&bid.quantity);
        connection
            .execute(
                "INSERT INTO bids VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                duckdb::params![
                    bid_id as i64,
                    format!("bid{bid_id}"),
                    bid.customer,
                    bid.exclusive_group,
                    bid.profile_block,
                    bid.price,
                    bid.curtailment_minimum,
                    peak_demand as i64
                ],
            )
            .unwrap();
        for (ti, qi) in bid.timestep.clone().zip(&bid.quantity) {
            connection
                .execute(
                    "INSERT INTO bids_profiles VALUES (?, ?, ?, ?)",
                    duckdb::params![
                        bid_id as i64,
                        format!("bid_profiles-bid{bid_id}-demand"),
                        ti,
                        qi / peak_demand
                    ],
                )
                .unwrap();
        }
    }
}

/// `compute_solution_from_selected_bids(bid_blocks, expected_bids_ids, operational_cost)`.
fn compute_solution_from_selected_bids(
    bid_blocks: &[BidBlock],
    expected_bids_ids: &[usize],
    operational_cost: f64,
) -> f64 {
    let bids: Vec<_> = expected_bids_ids
        .iter()
        .map(|&id| &bid_blocks[id - 1])
        .collect();
    let expected_total_quantity: f64 = bids
        .iter()
        .map(|bid| bid.quantity.iter().sum::<f64>())
        .sum();
    let expected_demand_value: f64 = bids
        .iter()
        .map(|bid| bid.quantity.iter().map(|q| q * bid.price).sum::<f64>())
        .sum();
    let expected_supply_value = operational_cost * expected_total_quantity;
    expected_supply_value - expected_demand_value
}

#[derive(Clone, Copy)]
struct TimestepWindow {
    timestep_start: i64,
    timestep_end: i64,
}

/// `modify_input_for_bids!(connection; with_curtailment)`.
fn modify_input_for_bids(connection: &Connection, with_curtailment: bool) {
    let mut statement = connection
        .prepare("SELECT DISTINCT milestone_year FROM asset_milestone")
        .unwrap();
    let years = statement
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(years.len(), 1);
    let milestone_year = years[0];

    let timestep_window = connection
        .query_row(
            "SELECT MIN(timestep) AS timestep_start, MAX(timestep) AS timestep_end
             FROM profiles_rep_periods",
            [],
            |row| {
                Ok(TimestepWindow {
                    timestep_start: row.get(0)?,
                    timestep_end: row.get(1)?,
                })
            },
        )
        .unwrap();

    create_assets_for_bids(
        connection,
        milestone_year,
        timestep_window,
        with_curtailment,
    );
    create_flows_for_bids(connection, milestone_year);
    create_profiles_for_bids(connection, milestone_year, timestep_window);
}

/// `create_assets_for_bids!`: a `consumer` asset per bid block with
/// `capacity = 1`, `consumer_balance_sense = "=="`, basic integer unit
/// commitment, `peak_demand` from the profile, `initial_units = 1`, a single
/// partition for the full period and a unique profile per bid.
fn create_assets_for_bids(
    connection: &Connection,
    milestone_year: i64,
    timestep_window: TimestepWindow,
    with_curtailment: bool,
) {
    let commission_year = format!("{milestone_year} AS commission_year");
    let milestone_year = format!("{milestone_year} AS milestone_year");
    let timestep_start = timestep_window.timestep_start;
    let timestep_end = timestep_window.timestep_end;

    let min_operating_point = if with_curtailment {
        "curtailment_minimum"
    } else {
        "1.0"
    };
    from_bids_insert_into(
        connection,
        "asset",
        &format!(
            "asset,
            'consumer' AS type,
            1.0 AS capacity,
            '==' AS consumer_balance_sense,
            {min_operating_point} AS min_operating_point,
            'basic' AS unit_commitment,
            true AS unit_commitment_integer,
            "
        ),
    );
    from_bids_insert_into(
        connection,
        "asset_milestone",
        &format!("asset, {milestone_year}, peak_demand"),
    );
    from_bids_insert_into(
        connection,
        "asset_commission",
        &format!("asset, {commission_year}"),
    );
    from_bids_insert_into(
        connection,
        "asset_both",
        &format!("asset, {commission_year}, {milestone_year}, 1.0 AS initial_units"),
    );

    let rep_period = "1 AS rep_period";
    let specification = "'uniform' AS specification";
    let partition = format!("'{}' AS partition", timestep_end - timestep_start + 1);
    // Creating assets_rep_periods_partitions if necessary
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS assets_rep_periods_partitions
                (asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, specification VARCHAR, partition VARCHAR);",
        )
        .unwrap();
    from_bids_insert_into(
        connection,
        "assets_rep_periods_partitions",
        &format!("asset, {milestone_year}, {rep_period}, {specification}, {partition}"),
    );

    let profile_name = "'bid_profiles-bid' || bid_id::VARCHAR || '-demand' AS profile_name";
    from_bids_insert_into(
        connection,
        "assets_profiles",
        &format!("asset, {commission_year}, {profile_name}, 'demand' AS profile_type"),
    );
}

/// `create_flows_for_bids!`: a flow from the bids manager (any consumer) to
/// each bid with `operational_cost = -price`, and a loop flow per bid.
fn create_flows_for_bids(connection: &Connection, milestone_year: i64) {
    let commission_year = format!("{milestone_year} AS commission_year");
    let milestone_year = format!("{milestone_year} AS milestone_year");

    let consumer_used_for_bids: String = connection
        .query_row(
            "SELECT ANY_VALUE(asset) AS asset FROM asset WHERE type = 'consumer'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let from_asset = format!("'{consumer_used_for_bids}' AS from_asset");
    let to_asset = "asset AS to_asset";

    from_bids_insert_into(connection, "flow", &format!("{from_asset}, {to_asset}"));
    from_bids_insert_into(
        connection,
        "flow_milestone",
        &format!("{from_asset}, {to_asset}, {milestone_year}, -bids.price AS operational_cost"),
    );
    from_bids_insert_into(
        connection,
        "flow_commission",
        &format!("{from_asset}, {to_asset}, {commission_year}"),
    );

    // loops
    from_bids_insert_into(connection, "flow", "asset AS from_asset, asset AS to_asset");
    from_bids_insert_into(
        connection,
        "flow_milestone",
        &format!("asset AS from_asset, asset AS to_asset, {milestone_year}"),
    );
    from_bids_insert_into(
        connection,
        "flow_commission",
        &format!("asset AS from_asset, asset AS to_asset, {commission_year}"),
    );
}

/// `create_profiles_for_bids!`: one zero-padded profile per bid block.
fn create_profiles_for_bids(
    connection: &Connection,
    milestone_year: i64,
    timestep_window: TimestepWindow,
) {
    let rep_period = "1 AS rep_period";
    let timestep_start = timestep_window.timestep_start;
    let timestep_end = timestep_window.timestep_end;

    insert_into(
        connection,
        "profiles_rep_periods",
        &format!(
            "
            WITH cte_profile_names AS (SELECT DISTINCT profile_name FROM bids_profiles),
            cte_clean_profiles AS (
                SELECT
                    profile_name,
                    t AS timestep,
                    0.0 AS value,
                FROM cte_profile_names
                CROSS JOIN generate_series(1, {}) s(t)
            )
            SELECT
                cte_clean_profiles.profile_name,
                {milestone_year} AS milestone_year,
                {rep_period},
                cte_clean_profiles.timestep,
                COALESCE(bids_profiles.quantity, 0.0) AS value,
            FROM cte_clean_profiles
            LEFT JOIN bids_profiles
                ON cte_clean_profiles.profile_name = bids_profiles.profile_name
                AND cte_clean_profiles.timestep = bids_profiles.timestep
            ",
            timestep_end - timestep_start + 1
        ),
    );
}

/// `JuMP.@constraint` on an already built sparse model.
fn add_constraint(model: &mut SparseModel, constraint: Constraint, terms: &[(VariableId, f64)]) {
    let row = model.constraints.len();
    model.constraints.push(constraint);
    let mut column_starts = vec![0];
    let mut row_indices = Vec::new();
    let mut values = Vec::new();
    for column in 0..model.variables.len() {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            row_indices.push(model.row_indices[offset]);
            values.push(model.values[offset]);
        }
        let coefficient: f64 = terms
            .iter()
            .filter(|(variable, _)| variable.0 == column)
            .map(|(_, coefficient)| coefficient)
            .sum();
        if coefficient != 0.0 {
            row_indices.push(row);
            values.push(coefficient);
        }
        column_starts.push(values.len());
    }
    model.column_starts = column_starts;
    model.row_indices = row_indices;
    model.values = values;
}

/// `modify_model_to_add_exclusive_group_constraints!`.
fn modify_model_to_add_exclusive_group_constraints(
    connection: &Connection,
    compiled: &mut CompiledModel,
) {
    let mut statement = connection
        .prepare(
            "SELECT customer, exclusive_group, var_units_on.id
             FROM bids
             LEFT JOIN var_units_on
                 ON 'bid' || bids.bid_id::VARCHAR = var_units_on.asset
             ORDER BY customer, exclusive_group, var_units_on.id",
        )
        .unwrap();
    let mut groups: BTreeMap<(String, i64), Vec<usize>> = BTreeMap::new();
    for row in statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, usize>(2)?,
            ))
        })
        .unwrap()
    {
        let (customer, exclusive_group, id) = row.unwrap();
        groups
            .entry((customer, exclusive_group))
            .or_default()
            .push(id);
    }
    for ((customer, exclusive_group), units_on_ids) in groups {
        if units_on_ids.len() > 1 {
            let var = variable_container(compiled, "var_units_on").to_vec();
            let terms: Vec<_> = units_on_ids.iter().map(|&id| (var[id - 1], 1.0)).collect();
            add_constraint(
                &mut compiled.model,
                Constraint {
                    name: format!("exclusive_group[{customer},{exclusive_group}]"),
                    lower: f64::NEG_INFINITY,
                    upper: 1.0,
                },
                &terms,
            );
        }
    }
}

/// `run_scenario_with_bids(bid_blocks; capacity, operational_cost, with_curtailment)`:
/// returns the connection, the model (`energy_problem.model` and indices) and
/// the solve result. Upstream also writes `test_bids.lp`, a side effect that
/// is not asserted on and not ported.
fn run_scenario_with_bids(
    bid_blocks: &[BidBlock],
    capacity: f64,
    operational_cost: f64,
    with_curtailment: bool,
) -> (Connection, CompiledModel, SolveResult) {
    let connection = create_problem(capacity, operational_cost);
    create_bids_tables(&connection, bid_blocks);
    modify_input_for_bids(&connection, with_curtailment);

    let mut compiled = compile_model_with_metadata(&connection).unwrap();

    modify_model_to_add_exclusive_group_constraints(&connection, &mut compiled);

    let solver = solver(&[]);
    let mut result = solver.solve(&compiled.model).unwrap();
    if let Some(solution) = result.solution.as_mut() {
        // save_solution!(energy_problem; compute_duals = true)
        let (columns, rows) = fixed_integer_duals(&solver, &compiled.model, solution).unwrap();
        solution.dual_columns = Some(columns);
        solution.dual_rows = Some(rows);
        save_solution(&connection, &compiled, solution, true).unwrap();
    }

    (connection, compiled, result)
}

fn solved(result: &SolveResult) -> bool {
    result.status == TerminationStatus::Optimal && result.solution.is_some()
}

fn objective(result: &SolveResult) -> f64 {
    result.solution.as_ref().map_or(f64::NAN, |s| s.objective)
}

// ---------------------------------------------------------------------------
// Test items
// ---------------------------------------------------------------------------

fn lookup_ids(connection: &Connection, table: &str) -> BTreeMap<(String, i64), usize> {
    let mut statement = connection
        .prepare(&format!("SELECT asset, time_block_start, id FROM {table}"))
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, i64>(1)?),
                row.get::<_, usize>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    rows
}

#[test]
fn demoses_workaround_creates_the_expected_constraints() {
    let bid_blocks = bid_blocks();
    let (connection, energy_problem, _) = run_scenario_with_bids(&bid_blocks, 999.0, 3.14, true);

    // Year and rep_period are not required below because there's only one of them in this problem

    let var_flow = variable_container(&energy_problem, "var_flow");
    let var_units_on = variable_container(&energy_problem, "var_units_on");

    let cons_balance_consumer_lookup = lookup_ids(&connection, "cons_balance_consumer");
    let cons_min_output_flow_with_unit_commitment_lookup =
        lookup_ids(&connection, "cons_min_output_flow_with_unit_commitment");
    let cons_max_output_flow_with_unit_commitment_lookup =
        lookup_ids(&connection, "cons_max_output_flow_with_unit_commitment");

    let mut statement = connection
        .prepare("SELECT from_asset, to_asset, time_block_start, id FROM var_flow")
        .unwrap();
    let var_flow_lookup: BTreeMap<(String, String, i64), VariableId> = statement
        .query_map([], |row| {
            Ok((
                (row.get(0)?, row.get(1)?, row.get(2)?),
                var_flow[row.get::<_, usize>(3)? - 1],
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut statement = connection
        .prepare("SELECT asset, id FROM var_units_on")
        .unwrap();
    let var_units_on_lookup: BTreeMap<String, VariableId> = statement
        .query_map([], |row| {
            Ok((row.get(0)?, var_units_on[row.get::<_, usize>(1)? - 1]))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let flow = |from: &str, to: &str, timestep: i64| {
        var_flow_lookup[&(from.to_owned(), to.to_owned(), timestep)]
    };

    let bid_list: Vec<String> = (1..=bid_blocks.len()).map(|i| format!("bid{i}")).collect();

    let balance_consumer = get_cons_object(&energy_problem, "balance_consumer");
    let min_output_flow_with_unit_commitment =
        get_cons_object(&energy_problem, "min_output_flow_with_unit_commitment");
    let max_output_flow_with_unit_commitment =
        get_cons_object(&energy_problem, "max_output_flow_with_unit_commitment");
    let limit_units_on_aggregated_vintage_method =
        get_cons_object(&energy_problem, "limit_units_on_aggregated_vintage_method");

    // balance_consumer
    for timestep in 1..=12 {
        // At the Bid Manager
        let incoming = flow("Generator", "Bid Manager", timestep);
        let mut terms = vec![(incoming, 1.0)];
        terms.extend(
            bid_list
                .iter()
                .map(|bid| (flow("Bid Manager", bid, timestep), -1.0)),
        );
        let expected_cons = build_constraint(&terms, Set::EqualTo(0.0));

        let cons_id = cons_balance_consumer_lookup[&("Bid Manager".to_owned(), timestep)];
        let observed_cons = &balance_consumer[cons_id - 1];

        assert!(is_constraint_equal(&expected_cons, observed_cons));

        // At the bid itself
        for (bid_id, bid) in bid_list.iter().enumerate() {
            let incoming = flow("Bid Manager", bid, timestep);
            let loop_flow = flow(bid, bid, timestep);
            let peak_demand = maximum(&bid_blocks[bid_id].quantity);
            let expected_cons = build_constraint(
                &[(incoming, 1.0), (loop_flow, -peak_demand)],
                Set::EqualTo(0.0),
            );

            let cons_id = cons_balance_consumer_lookup[&(bid.clone(), timestep)];
            let observed_cons = &balance_consumer[cons_id - 1];

            assert!(is_constraint_equal(&expected_cons, observed_cons));
        }
    }

    // min_output_flow_with_unit_commitment and max_output_flow_with_unit_commitment
    for timestep in 1..=12 {
        for (bid_id, bid) in bid_list.iter().enumerate() {
            let flow = flow(bid, bid, timestep);
            let units_on = var_units_on_lookup[bid];
            let profile_name = format!("bid_profiles-{bid}-demand");
            // energy_problem.profiles.rep_period[(profile_name, 2030, 1)].values[timestep]
            let demand_agg: f64 = connection
                .query_row(
                    "SELECT value FROM profiles_rep_periods
                     WHERE profile_name = ? AND milestone_year = 2030 AND rep_period = 1 AND timestep = ?",
                    duckdb::params![profile_name, timestep],
                    |row| row.get(0),
                )
                .unwrap();
            let curtailment_minimum = bid_blocks[bid_id].curtailment_minimum;

            // min
            let expected_cons = build_constraint(
                &[(flow, 1.0), (units_on, -curtailment_minimum * demand_agg)],
                Set::GreaterThan(0.0),
            );

            let cons_id =
                cons_min_output_flow_with_unit_commitment_lookup[&(bid.clone(), timestep)];
            let observed_cons = &min_output_flow_with_unit_commitment[cons_id - 1];

            assert!(is_constraint_equal(&expected_cons, observed_cons));

            // max
            let expected_cons =
                build_constraint(&[(flow, 1.0), (units_on, -demand_agg)], Set::LessThan(0.0));

            let cons_id =
                cons_max_output_flow_with_unit_commitment_lookup[&(bid.clone(), timestep)];
            let observed_cons = &max_output_flow_with_unit_commitment[cons_id - 1];

            assert!(is_constraint_equal(&expected_cons, observed_cons));
        }
    }

    // limit_units_on_aggregated_vintage_method
    for (bid_id, bid) in bid_list.iter().enumerate() {
        let units_on = var_units_on_lookup[bid];
        let expected_cons = build_constraint(&[(units_on, 1.0)], Set::LessThan(1.0));

        let cons_id = bid_id + 1;
        let observed_cons = &limit_units_on_aggregated_vintage_method[cons_id - 1];

        assert!(is_constraint_equal(&expected_cons, observed_cons));
    }
}

#[test]
fn demoses_workaround_for_bids_works_as_expected_without_curtailment() {
    let bid_blocks = bid_blocks();
    // Normal solution
    let connection = create_problem(1.0, 1.0);
    let energy_problem = run_default_scenario(&connection);
    assert_approx!(objective_value(&energy_problem), 0.0, rtol = 1e-5);
    drop(connection);

    let eps_below = 1.0 - 1e-4;
    let eps_above = 1.0 + 1e-4;

    for (capacity, operational_cost, expected_bids_ids) in [
        // We refrain from testing all cases, because it's too slow
        // These are a combination of:
        // - Increasing capacity at zero cost (note that the capacity bounds
        //   apply per timestep, so less than 10 KW is not enough for any bids)
        (9.0, 0.0, &[][..]),
        (10.0, 0.0, &[1][..]),       // A1 requires 10 KW at time 6
        (25.0, 0.0, &[1, 4][..]), // A1 requires 10 KW and B1 requires 15 KW at time 6 = 25 KW at time 6
        (60.0, 0.0, &[1, 3][..]), // A2(1) requires 60 KW at time 4
        (67.0, 0.0, &[1, 3, 4][..]), // A2(1) + B1 requires 67 KW at time 4
        (70.0, 0.0, &[1, 2][..]), // A2(2) requires 70 KW at time 4
        (77.0, 0.0, &[1, 2, 4][..]), // A2(2) + B1 requires 77 KW at time 4
        // - Increasing price at very high capacity
        (999.9, 0.001 * eps_below, &[1, 2, 4][..]),
        (999.9, 2.500 * eps_below, &[1, 2][..]),
        (999.9, 500.0 * eps_below, &[1][..]),
        (999.9, 500.0 * eps_above, &[][..]),
        // - Increasing price at capacity = 67 (to capture a different case)
        (67.0, 0.001 * eps_below, &[1, 3, 4][..]),
        (67.0, 1.500 * eps_below, &[1, 3][..]),
        (67.0, 500.0 * eps_below, &[1][..]),
        (67.0, 500.0 * eps_above, &[][..]),
    ] {
        // @testset "when capacity=$capacity, operational_cost=$operational_cost"
        let expected_solution =
            compute_solution_from_selected_bids(&bid_blocks, expected_bids_ids, operational_cost);

        let (connection, _, energy_problem) =
            run_scenario_with_bids(&bid_blocks, capacity, operational_cost, false);

        assert!(
            solved(&energy_problem),
            "when capacity={capacity}, operational_cost={operational_cost}"
        );
        let observed = objective(&energy_problem);
        assert!(
            crate::utils::isapprox(observed, expected_solution, 0.0, 1e-5),
            "when capacity={capacity}, operational_cost={operational_cost}: \
             {observed} is not approximately {expected_solution}"
        );

        drop(connection);
    }
}

#[test]
fn demoses_workaround_for_bids_works_as_expected_with_curtailment() {
    let bid_blocks = bid_blocks();
    let helper = |capacity: f64, operational_cost: f64| {
        run_scenario_with_bids(&bid_blocks, capacity, operational_cost, true)
    };

    // bid 3 happens at t=4,5 and bid 1 happens at t=6, i.e., no interaction between them
    // bid 3, t=4 is allowed to be curtailed up to 20%, i.e., is accepted in the range 48-60
    // test 1: at capacity = 50, curtail bid 3
    let (_connection, _, energy_problem) = helper(50.0, 1.2);
    let expected_solution = (50.0 + 20.0 + 10.0) * 1.2
        - (bid_blocks[0].price * bid_blocks[0].quantity.iter().sum::<f64>()
            + bid_blocks[2].price
                * bid_blocks[2]
                    .quantity
                    .iter()
                    .map(|q| q.min(50.0))
                    .sum::<f64>());
    assert!(solved(&energy_problem));
    assert_approx!(objective(&energy_problem), expected_solution, rtol = 1e-5);

    // test 2: at capacity = 47, cannot curtail below minimum, so don't accept bid 3
    let (_connection, _, energy_problem) = helper(47.0, 1.2);
    let expected_solution =
        10.0 * 1.2 - bid_blocks[0].price * bid_blocks[0].quantity.iter().sum::<f64>();
    assert!(solved(&energy_problem));
    assert_approx!(objective(&energy_problem), expected_solution, rtol = 1e-5);

    // test 3: at capacity = 60, no need to curtail, so just accept bid 3
    let (_connection, _, energy_problem) = helper(60.0, 1.2);
    let expected_solution = compute_solution_from_selected_bids(&bid_blocks, &[1, 3], 1.2);
    assert!(solved(&energy_problem));
    assert_approx!(objective(&energy_problem), expected_solution, rtol = 1e-5);
}
