use std::collections::BTreeMap;
use std::error::Error;
use std::io;
use std::time::Instant;

use duckdb::Connection;
use rayon::iter::{IntoParallelIterator, ParallelIterator};

use crate::constraints::{
    available_units::add_available_asset_units_constraints,
    capacity::{
        add_aggregated_capacity_constraints, add_binary_storage_capacity_constraints,
        add_compact_efficiency_capacity_constraints, add_compact_profile_capacity_constraints,
        add_limit_decommission_compact_constraints, CapacityDirection,
    },
    conditional_value_at_risk::add_scenario_tail_excess_constraints,
    consumer::add_consumer_constraints,
    conversion::add_conversion_constraints,
    create::compute_constraints_indices,
    energy::add_energy_constraints,
    flows_relationships::add_flows_relationships_constraints,
    investment_group::add_investment_group_constraints,
    min_output_flow::add_min_output_flow_without_unit_commitment_constraints,
    power_flow::add_dc_power_flow_constraints,
    ramping_and_unit_commitment::{
        add_commitment_output_limits, add_ramping_with_commitment, add_ramping_without_commitment,
        add_units_on_limits,
    },
    storage::{
        add_accumulated_storage_balances, add_accumulated_storage_extrema_bounds,
        add_inter_period_storage_balances, add_inter_period_storage_level_bounds,
        add_intra_period_storage_level_bounds, add_rolling_intra_period_storage_balances,
        add_storage_cycling_constraints, StorageLevelBound,
    },
    transport::{add_capacity_limits_transport_flows, add_minimum_transport_flow_constraints},
    unit_commitment_logic::add_uc_logic_constraints,
    unit_commitment_maximum_up_time::add_maximum_up_time_constraints,
    unit_commitment_minimum_down_time::add_minimum_down_time_constraints,
    unit_commitment_minimum_up_time::add_minimum_up_time_constraints,
    vintage_flow::add_vintage_flow_sum_constraints,
};
use crate::data_preparation::{
    calculate_stochastic_scenario_probabilities, create_highest_resolution_table,
    create_lowest_resolution_table, create_merged_tables, create_unrolled_partition_tables,
    populate_with_defaults,
};
use crate::data_validation::validate_data;
use crate::expressions::{
    conditional_value_at_risk::total_operational_cost_per_scenario,
    multi_year::{create_multi_year_expressions, MultiYearVariables},
    operational_costs::{flow_operational_costs, other_operational_costs, OtherOperationalCost},
    storage::add_storage_expressions,
};
use crate::io::create_empty_unless_exists;
use crate::matrix::{ModelBuilder, ObjectiveComponent, ObjectiveSense, SparseModel};
use crate::model_preparation::get_model_parameters;
use crate::objectives::{
    assets_fixed_cost_aggregated_vintage_method::add_assets_fixed_cost_aggregated_vintage_method,
    assets_fixed_cost_compact_vintage_method::add_assets_fixed_cost_compact_vintage_method,
    assets_investment_cost::add_assets_investment_cost,
    conditional_value_at_risk_term::add_conditional_value_at_risk_term,
    create::prepare_objective_tables, flows_fixed_cost::add_flows_fixed_cost,
    flows_investment_cost::add_flows_investment_cost,
    flows_operational_cost::add_flows_operational_cost,
    start_up_shut_down_operational_cost::add_start_up_shut_down_operational_cost,
    storage_assets_energy_fixed_cost::add_storage_assets_energy_fixed_cost,
    storage_assets_energy_investment_cost::add_storage_assets_energy_investment_cost,
    units_on_operational_cost::add_units_on_operational_cost,
    vintage_flows_operational_cost::add_vintage_flows_operational_cost,
};
pub use crate::structures::{CompiledModel, ConstraintAttachment, VariableTable};
use crate::threads::default_thread_count;
use crate::variables::{
    conditional_value_at_risk::add_conditional_value_at_risk_variables,
    create::compute_variables_indices,
    decommission::add_decommission_variables,
    flows::{add_flow_variables, add_vintage_flow_variables},
    investments::add_investment_variables,
    power_flow::add_power_flow_variables,
    storage::add_storage_variables,
    unit_commitment::{add_start_up_and_shut_down_variables, add_unit_commitment_variables},
};

const OPTIONAL_TABLES: &[&str] = &[
    "assets_rep_periods_partitions",
    "flows_rep_periods_partitions",
    "assets_timeframe_partitions",
    "flows_relationships",
    "stochastic_scenario",
    "investment_group_asset",
    "investment_group_asset_membership",
    "assets_profiles",
    "assets_timeframe_profiles",
    "flows_profiles",
    "profiles_rep_periods",
    "profiles_timeframe",
];

/// Normalize, validate and compile the input data.
pub fn compile_model(connection: &Connection) -> Result<SparseModel, Box<dyn Error>> {
    Ok(compile_model_with_metadata(connection)?.model)
}

fn attach_rows(
    connection: &Connection,
    attachments: &mut Vec<ConstraintAttachment>,
    rows: Vec<usize>,
    groups: &[(&'static str, &[&'static str], bool)],
) -> Result<(), TaskError> {
    let mut offset: usize = 0;
    for &(table, names, interleaved) in groups {
        let count: usize =
            connection.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })?;
        let length = count
            .checked_mul(names.len())
            .ok_or("constraint mapping size overflow")?;
        let end = offset
            .checked_add(length)
            .ok_or("constraint mapping size overflow")?;
        let group = rows.get(offset..end).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("incomplete constraint mapping for {table}"),
            )
        })?;
        for (column, &name) in names.iter().enumerate() {
            let indices = if interleaved {
                group
                    .iter()
                    .skip(column)
                    .step_by(names.len())
                    .copied()
                    .collect()
            } else {
                group[column * count..(column + 1) * count].to_vec()
            };
            attachments.push(ConstraintAttachment {
                table_name: table,
                name,
                rows: indices,
            });
        }
        offset = end;
    }
    if offset != rows.len() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "unmapped attached constraints").into(),
        );
    }
    Ok(())
}

type TaskError = Box<dyn Error + Send + Sync>;

/// For step functions whose error type cannot cross threads.
fn into_task_error(error: Box<dyn Error>) -> TaskError {
    error.to_string().into()
}

type ConstraintWork<'a> = Box<
    dyn FnOnce(
            &Connection,
            &mut ModelBuilder,
            &mut Vec<ConstraintAttachment>,
        ) -> Result<(), TaskError>
        + Send
        + 'a,
>;

struct ConstraintTask<'a> {
    key: String,
    run: ConstraintWork<'a>,
}

/// Run the constraint tasks and add their rows to `model` in task order, so
/// the compiled model does not depend on the number of threads. With more
/// than one thread, every task gets its own DuckDB connection and constraint
/// block; the tasks only read from the database.
fn run_constraint_tasks(
    connection: &Connection,
    model: &mut ModelBuilder,
    tasks: Vec<ConstraintTask<'_>>,
    pool: &rayon::ThreadPool,
    attachments: &mut Vec<ConstraintAttachment>,
    timings: &mut BTreeMap<String, f64>,
) -> Result<(), TaskError> {
    if pool.current_num_threads() <= 1 {
        for task in tasks {
            let start = Instant::now();
            (task.run)(connection, model, attachments)?;
            *timings.entry(task.key).or_insert(0.0) += start.elapsed().as_secs_f64();
        }
        return Ok(());
    }
    let jobs = tasks
        .into_iter()
        .map(|task| Ok((task, connection.try_clone()?, model.constraint_block())))
        .collect::<duckdb::Result<Vec<_>>>()?;
    let results: Vec<Result<_, TaskError>> = pool.install(|| {
        jobs.into_par_iter()
            .map(|(task, connection, mut block)| {
                let start = Instant::now();
                let mut local = Vec::new();
                (task.run)(&connection, &mut block, &mut local)?;
                Ok((task.key, start.elapsed().as_secs_f64(), block, local))
            })
            .collect()
    });
    for result in results {
        let (key, seconds, block, local) = result?;
        let offset = model.append_constraint_block(block)?;
        for mut attachment in local {
            for row in &mut attachment.rows {
                *row += offset;
            }
            attachments.push(attachment);
        }
        *timings.entry(key).or_insert(0.0) += seconds;
    }
    Ok(())
}

/// Options for compiling a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileOptions {
    /// Threads used to build the model; 1 builds serially. Defaults to
    /// [`default_thread_count`]. The compiled model is identical for any value.
    pub threads: usize,
    /// DuckDB threads (`SET threads`) for the connection's database; `None`
    /// uses `threads`.
    pub duckdb_threads: Option<usize>,
    /// Mirrors upstream's low-level skip_validation option. Normal scenario
    /// execution always validates.
    pub skip_validation: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            threads: default_thread_count(),
            duckdb_threads: None,
            skip_validation: false,
        }
    }
}

pub fn compile_model_with_metadata(
    connection: &Connection,
) -> Result<CompiledModel, Box<dyn Error>> {
    Ok(compile_model_with_timings(connection, false)?.0)
}

/// The explicit validation opt-out mirrors upstream's low-level skip_validation
/// option. Normal scenario execution always validates.
pub fn compile_model_with_timings(
    connection: &Connection,
    skip_validation: bool,
) -> Result<(CompiledModel, BTreeMap<String, f64>), Box<dyn Error>> {
    compile_model_with_options(
        connection,
        &CompileOptions {
            skip_validation,
            ..CompileOptions::default()
        },
    )
}

pub fn compile_model_with_options(
    connection: &Connection,
    options: &CompileOptions,
) -> Result<(CompiledModel, BTreeMap<String, f64>), Box<dyn Error>> {
    compile_impl(connection, options, None)
}

pub(crate) fn compile_rolling_model(
    connection: &Connection,
    initial_levels: &BTreeMap<(String, i32), f64>,
) -> Result<CompiledModel, Box<dyn Error>> {
    Ok(compile_impl(connection, &CompileOptions::default(), Some(initial_levels))?.0)
}

fn compile_impl(
    connection: &Connection,
    options: &CompileOptions,
    initial_levels: Option<&BTreeMap<(String, i32), f64>>,
) -> Result<(CompiledModel, BTreeMap<String, f64>), Box<dyn Error>> {
    let threads = options.threads.max(1);
    let duckdb_threads = options.duckdb_threads.unwrap_or(threads).max(1);
    connection.execute_batch(&format!("SET threads = {duckdb_threads}"))?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let skip_validation = options.skip_validation;
    let mut timings = BTreeMap::new();
    let mut constraint_attachments = Vec::new();
    // Sub-step timings use "<phase>/<step>" keys; they break down, and are
    // already included in, the corresponding top-level phase timing.
    macro_rules! timed {
        ($key:expr, $work:expr) => {{
            let start = Instant::now();
            let result = $work;
            *timings.entry(String::from($key)).or_insert(0.0) += start.elapsed().as_secs_f64();
            result
        }};
    }
    macro_rules! attach {
        ($work:expr, $( $table:literal => [$($name:literal),+] ),+ $(,)?) => {{
            timed!(format!("constraints/{}", [$($table),+][0]), {
                let rows = $work?;
                attach_rows(connection, &mut constraint_attachments, rows,
                    &[$((concat!("cons_", $table), &[$($name),+], false)),+])
                    .map_err(|error| -> Box<dyn Error> { error })?;
            })
        }};
    }
    macro_rules! phase {
        ($name:literal, $work:expr) => {{
            let start = Instant::now();
            let result = $work;
            timings.insert($name.to_owned(), start.elapsed().as_secs_f64());
            result
        }};
    }
    phase!("defaults", populate_with_defaults(connection))?;
    let start = Instant::now();
    for &table in OPTIONAL_TABLES {
        create_empty_unless_exists(connection, table)?;
    }
    calculate_stochastic_scenario_probabilities(connection)?;
    timings.insert(
        "optional_tables_and_scenarios".into(),
        start.elapsed().as_secs_f64(),
    );
    if !skip_validation {
        phase!("validation", validate_data(connection))?;
    }
    phase!("partitions", create_unrolled_partition_tables(connection))?;
    phase!("merged_tables", create_merged_tables(connection))?;
    phase!(
        "lowest_resolution",
        create_lowest_resolution_table(connection)
    )?;
    phase!(
        "highest_resolution",
        create_highest_resolution_table(connection)
    )?;
    phase!("variable_indices", compute_variables_indices(connection))?;
    phase!(
        "constraint_indices",
        compute_constraints_indices(connection)
    )?;
    let start = Instant::now();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0)?;
    let flows = timed!("variables/flow", add_flow_variables(connection, &mut model))?;
    let investments = timed!(
        "variables/investment",
        add_investment_variables(connection, &mut model)
    )?;
    let vintage_flows = timed!(
        "variables/vintage_flow",
        add_vintage_flow_variables(connection, &mut model)
    )?;
    let decommissions = timed!(
        "variables/decommission",
        add_decommission_variables(connection, &mut model)
    )?;
    let units_on = timed!(
        "variables/units_on",
        add_unit_commitment_variables(connection, &mut model)
    )?;
    let (start_up, shut_down) = timed!(
        "variables/start_up_shut_down",
        add_start_up_and_shut_down_variables(connection, &mut model)
    )?;
    let angles = timed!(
        "variables/electricity_angle",
        add_power_flow_variables(connection, &mut model)
    )?;
    let storage = timed!(
        "variables/storage",
        add_storage_variables(connection, &mut model)
    )?;
    let risk = timed!(
        "variables/conditional_value_at_risk",
        add_conditional_value_at_risk_variables(connection, &mut model)
    )?;
    timings.insert("variables".into(), start.elapsed().as_secs_f64());
    let start = Instant::now();
    let availability = create_multi_year_expressions(
        connection,
        &MultiYearVariables {
            assets_investment: &investments.assets,
            assets_decommission: &decommissions.assets,
            assets_investment_energy: &investments.assets_energy,
            assets_decommission_energy: &decommissions.assets_energy,
            flows_investment: &investments.flows,
            flows_decommission: &decommissions.flows,
        },
    )?;
    let energy_capacity = add_storage_expressions(connection, &availability)?;
    timings.insert(
        "availability_expressions".into(),
        start.elapsed().as_secs_f64(),
    );
    let start = Instant::now();
    let tasks: Vec<ConstraintTask<'_>> = {
        let flows = &flows;
        let vintage_flows = &vintage_flows;
        let investments = &investments;
        let units_on = &units_on;
        let start_up = &start_up;
        let shut_down = &shut_down;
        let angles = &angles;
        let storage = &storage;
        let availability = &availability;
        let energy_capacity = &energy_capacity;
        macro_rules! task {
            ($key:expr, |$c:ident, $m:ident, $a:ident| $body:expr) => {
                ConstraintTask {
                    key: $key,
                    run: Box::new(
                        move |$c: &Connection,
                              $m: &mut ModelBuilder,
                              $a: &mut Vec<ConstraintAttachment>|
                              -> Result<(), TaskError> {
                            $body;
                            Ok(())
                        },
                    ),
                }
            };
        }
        macro_rules! cons {
            (|$c:ident, $m:ident| $work:expr, $interleaved:literal,
             $( $table:literal => [$($name:literal),+] ),+ $(,)?) => {
                task!(format!("constraints/{}", [$($table),+][0]), |$c, $m, attachments| {
                    let rows = $work?;
                    attach_rows($c, attachments, rows,
                        &[$((concat!("cons_", $table), &[$($name),+], $interleaved)),+])?
                })
            };
        }
        vec![
            cons!(|c, m| add_consumer_constraints(c, m, flows), false,
                "balance_consumer" => ["balance_consumer"]),
            cons!(|c, m| add_conversion_constraints(c, m, flows), false,
                "balance_conversion" => ["balance_conversion"]),
            cons!(|c, m| add_aggregated_capacity_constraints(
                c,
                m,
                flows,
                &availability.assets_aggregated,
                CapacityDirection::Incoming,
            ), false,
                "capacity_incoming_aggregated_vintage_method" => ["max_input_flows_limit_aggregated_vintage_method"]),
            cons!(|c, m| add_aggregated_capacity_constraints(
                c,
                m,
                flows,
                &availability.assets_aggregated,
                CapacityDirection::Outgoing,
            ), false,
                "capacity_outgoing_aggregated_vintage_method" => ["max_output_flows_limit_aggregated_vintage_method"]),
            cons!(|c, m| add_limit_decommission_compact_constraints(c, m, &availability.assets_compact), false,
                "limit_decommission_compact_vintage_method" => ["limit_decommission_compact_vintage_method"]),
            cons!(|c, m| add_compact_profile_capacity_constraints(c, m, flows, &availability.assets_compact), false,
                "capacity_outgoing_compact_profiles_vintage_method" => ["max_output_flows_limit_compact_profiles_vintage_method"]),
            cons!(|c, m| add_compact_efficiency_capacity_constraints(c, m, vintage_flows, &availability.assets_compact), false,
                "capacity_outgoing_compact_efficiencies_vintage_method" => ["max_output_flows_limit_compact_efficiencies_vintage_method"]),
            cons!(|c, m| add_binary_storage_capacity_constraints(
                c,
                m,
                flows,
                &storage.is_charging,
                &availability.assets_aggregated,
            ), true,
                "capacity_incoming_aggregated_vintage_method_non_investable_storage_with_binary" => ["max_input_flows_limit_aggregated_vintage_method_non_investable_storage_with_binary"],
                "capacity_outgoing_aggregated_vintage_method_non_investable_storage_with_binary" => ["max_output_flows_limit_aggregated_vintage_method_non_investable_storage_with_binary"],
                "capacity_incoming_aggregated_vintage_method_investable_storage_with_binary" => ["max_input_flows_limit_aggregated_vintage_method_investable_storage_with_binary_and__with_investment_variable", "max_input_flows_limit_aggregated_vintage_method_investable_storage_with_binary_and__with_investment_max_limit"],
                "capacity_outgoing_aggregated_vintage_method_investable_storage_with_binary" => ["max_output_flows_limit_aggregated_vintage_method_investable_storage_with_binary_and_with_investment_variable", "max_output_flows_limit_aggregated_vintage_method_investable_storage_with_binary_and_with_investment_max_limit"],
            ),
            cons!(|c, m| add_min_output_flow_without_unit_commitment_constraints(
                c,
                m,
                flows,
                &availability.assets_aggregated,
                &availability.assets_compact,
            ), false,
                "min_output_flow_without_unit_commitment_aggregated_vintage_method" => ["min_output_flow_without_unit_commitment_aggregated_vintage_method"],
                "min_output_flow_without_unit_commitment_compact_vintage_method" => ["min_output_flow_without_unit_commitment_compact_vintage_method"]),
            task!(
                "constraints/transport_flow_limit_aggregated_vintage_method".into(),
                |c, m, a| {
                    let (max, min) = add_capacity_limits_transport_flows(
                        c,
                        m,
                        flows,
                        &availability.flow_export_aggregated,
                        &availability.flow_import_aggregated,
                    )?;
                    attach_rows(
                        c,
                        a,
                        max,
                        &[(
                            "cons_transport_flow_limit_aggregated_vintage_method",
                            &["max_transport_flow_limit_aggregated_vintage_method"],
                            false,
                        )],
                    )?;
                    attach_rows(
                        c,
                        a,
                        min,
                        &[(
                            "cons_transport_flow_limit_aggregated_vintage_method",
                            &["min_transport_flow_limit_aggregated_vintage_method"],
                            false,
                        )],
                    )?
                }
            ),
            cons!(|c, m| add_minimum_transport_flow_constraints(c, m, flows, vintage_flows), false,
                "min_outgoing_flow_for_transport_flows_without_unit_commitment" => ["min_output_flows_limit_for_transport_flows_without_unit_commitment"],
                "min_outgoing_flow_for_transport_vintage_flows" => ["min_output_flows_limit_for_transport_vintage_flows"],
                "min_incoming_flow_for_transport_flows" => ["min_input_flows_limit_for_transport_flows"]),
            cons!(|c, m| add_vintage_flow_sum_constraints(c, m, flows, vintage_flows), false,
                "vintage_flow_sum_compact_efficiencies_vintage_method" => ["vintage_flow_sum_compact_efficiencies_vintage_method"]),
            cons!(|c, m| add_flows_relationships_constraints(c, m, flows), false,
                "flows_relationships" => ["flows_relationships"]),
            cons!(|c, m| add_dc_power_flow_constraints(c, m, flows, angles), false,
                "dc_power_flow" => ["dc_power_flow"]),
            task!("constraints/available_asset_units".into(), |c, m, a| {
                let (max, min) = add_available_asset_units_constraints(
                    c,
                    m,
                    &availability.assets_aggregated,
                    &availability.assets_compact,
                )?;
                attach_rows(
                    c,
                    a,
                    max,
                    &[(
                        "cons_max_available_asset_units",
                        &["max_available_asset_units"],
                        false,
                    )],
                )?;
                attach_rows(
                    c,
                    a,
                    min,
                    &[(
                        "cons_min_available_asset_units",
                        &["min_available_asset_units"],
                        false,
                    )],
                )?
            }),
            cons!(|c, m| add_investment_group_constraints(
                c,
                m,
                &investments.assets,
                &availability.assets_aggregated,
                &availability.assets_compact,
            ), false,
                "group_investment" => ["investment_group"]),
            cons!(|c, m| add_uc_logic_constraints(c, m, units_on, start_up, shut_down), false,
                "unit_commitment_logic" => ["unit_commitment_logic"]),
            cons!(|c, m| add_units_on_limits(
                c,
                m,
                units_on,
                &availability.assets_aggregated,
                &availability.assets_compact,
            ).map_err(into_task_error), false,
                "limit_units_on_aggregated_vintage_method" => ["limit_units_on_aggregated_vintage_method"],
                "limit_units_on_compact_vintage_method" => ["limit_units_on_compact_vintage_method"]),
            cons!(|c, m| add_commitment_output_limits(c, m, units_on, flows).map_err(into_task_error), false,
                "min_output_flow_with_unit_commitment" => ["min_output_flow_with_unit_commitment"],
                "max_output_flow_with_unit_commitment" => ["max_output_flow_with_unit_commitment"]),
            cons!(|c, m| add_ramping_with_commitment(c, m, flows, units_on).map_err(into_task_error), false,
                "max_ramp_with_unit_commitment" => ["max_ramp_up_with_unit_commitment", "max_ramp_down_with_unit_commitment", "max_output_flow_during_start_up", "max_output_flow_during_shut_down"]),
            cons!(|c, m| add_ramping_without_commitment(
                c,
                m,
                flows,
                &availability.assets_aggregated,
                &availability.assets_compact,
            ).map_err(into_task_error), false,
                "max_ramp_without_unit_commitment_aggregated_vintage_method" => ["max_ramp_up_without_unit_commitment_aggregated_vintage_method", "max_ramp_down_without_unit_commitment_aggregated_vintage_method"],
                "max_ramp_without_unit_commitment_compact_vintage_method" => ["max_ramp_up_without_unit_commitment_compact_vintage_method", "max_ramp_down_without_unit_commitment_compact_vintage_method"]),
            cons!(|c, m| add_minimum_up_time_constraints(c, m, units_on, start_up), false,
                "minimum_up_time" => ["minimum_up_time"]),
            cons!(|c, m| add_maximum_up_time_constraints(c, m, units_on, start_up), false,
                "maximum_up_time" => ["maximum_up_time"]),
            cons!(|c, m| add_minimum_down_time_constraints(
                c,
                m,
                units_on,
                shut_down,
                &availability.assets_aggregated,
                &availability.assets_compact,
            ), false,
                "minimum_down_time_aggregated_vintage_method" => ["minimum_down_time_aggregated_vintage_method"],
                "minimum_down_time_compact_vintage_method" => ["minimum_down_time_compact_vintage_method"]),
            cons!(|c, m| add_energy_constraints(c, m, flows), false,
                "max_energy_inter_period" => ["max_energy_inter_period"],
                "min_energy_inter_period" => ["min_energy_inter_period"]),
            cons!(|c, m| add_rolling_intra_period_storage_balances(
                c,
                m,
                &storage.intra,
                flows,
                energy_capacity,
                initial_levels,
            ), false,
                "balance_storage_rep_period" => ["balance_storage_rep_period"]),
            cons!(|c, m| add_accumulated_storage_balances(c, m, &storage.accumulated, flows), false,
                "accumulated_storage_intra_period" => ["accumulated_storage_intra_period"]),
            cons!(|c, m| add_accumulated_storage_extrema_bounds(
                c,
                m,
                &storage.accumulated,
                &storage.max_increase,
                &storage.max_decrease,
            ), true,
                "storage_level_intra_rep_period_bounds" => ["max_storage_level_increase_intra_rep_period_limit", "max_storage_level_decrease_intra_rep_period_limit"]),
            cons!(|c, m| add_inter_period_storage_balances(
                c,
                m,
                &storage.inter,
                &storage.accumulated,
                energy_capacity,
            ), false,
                "balance_storage_inter_period" => ["balance_storage_inter_period"]),
            cons!(|c, m| add_intra_period_storage_level_bounds(
                c,
                m,
                &storage.intra,
                energy_capacity,
                StorageLevelBound::Minimum,
            ), false,
                "min_storage_level_intra_rep_period_limit" => ["min_storage_level_intra_rep_period_limit"]),
            cons!(|c, m| add_inter_period_storage_level_bounds(
                c,
                m,
                &storage.inter,
                &storage.max_decrease,
                energy_capacity,
                StorageLevelBound::Minimum,
            ), false,
                "min_storage_level_inter_period_limit" => ["min_storage_level_inter_period_limit"]),
            cons!(|c, m| add_intra_period_storage_level_bounds(
                c,
                m,
                &storage.intra,
                energy_capacity,
                StorageLevelBound::Maximum,
            ), false,
                "max_storage_level_intra_rep_period_limit" => ["max_storage_level_intra_rep_period_limit"]),
            cons!(|c, m| add_inter_period_storage_level_bounds(
                c,
                m,
                &storage.inter,
                &storage.max_increase,
                energy_capacity,
                StorageLevelBound::Maximum,
            ), false,
                "max_storage_level_inter_period_limit" => ["max_storage_level_inter_period_limit"]),
            task!(
                "constraints/storage_cycling".into(),
                |c, m, _attachments| {
                    add_storage_cycling_constraints(
                        c,
                        m,
                        &storage.intra,
                        &storage.inter,
                        energy_capacity,
                    )?
                }
            ),
        ]
    };
    run_constraint_tasks(
        connection,
        &mut model,
        tasks,
        &pool,
        &mut constraint_attachments,
        &mut timings,
    )
    .map_err(|error| -> Box<dyn Error> { error })?;

    timings.insert("constraints".into(), start.elapsed().as_secs_f64());
    let start = Instant::now();
    let parameters = get_model_parameters(connection)?;
    let lambda = parameters.lambda.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing risk aversion weight")
    })?;
    let alpha = parameters.alpha.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing risk confidence level")
    })?;
    timed!(
        "objective/prepare_tables",
        prepare_objective_tables(connection, &parameters)
    )?;
    let step = Instant::now();
    model.begin_objective_component("assets_investment_cost", 1.0);
    add_assets_investment_cost(connection, &mut model, &investments.assets)?;
    model.begin_objective_component("flows_investment_cost", 1.0);
    add_flows_investment_cost(connection, &mut model, &investments.flows)?;
    model.begin_objective_component("storage_assets_energy_investment_cost", 1.0);
    add_storage_assets_energy_investment_cost(connection, &mut model, &investments.assets_energy)?;
    model.begin_objective_component("assets_fixed_cost_aggregated_vintage_method", 1.0);
    add_assets_fixed_cost_aggregated_vintage_method(
        connection,
        &mut model,
        &availability.assets_aggregated,
    )?;
    model.begin_objective_component("assets_fixed_cost_compact_vintage_method", 1.0);
    add_assets_fixed_cost_compact_vintage_method(
        connection,
        &mut model,
        &availability.assets_compact,
    )?;
    model.begin_objective_component("storage_assets_energy_fixed_cost", 1.0);
    add_storage_assets_energy_fixed_cost(connection, &mut model, &availability.energy_aggregated)?;
    model.begin_objective_component("flows_fixed_cost", 1.0);
    add_flows_fixed_cost(
        connection,
        &mut model,
        &availability.flow_export_aggregated,
        &availability.flow_import_aggregated,
    )?;
    timings.insert(
        "objective/investment_and_fixed_costs".into(),
        step.elapsed().as_secs_f64(),
    );
    let step = Instant::now();
    let flow_cost = flow_operational_costs(connection, &flows)?;
    let vintage_cost = other_operational_costs(
        connection,
        &vintage_flows,
        OtherOperationalCost::VintageFlow,
    )?;
    let units_cost = other_operational_costs(connection, &units_on, OtherOperationalCost::UnitsOn)?;
    let startup_cost =
        other_operational_costs(connection, &start_up, OtherOperationalCost::StartUp)?;
    let shutdown_cost =
        other_operational_costs(connection, &shut_down, OtherOperationalCost::ShutDown)?;
    timings.insert(
        "objective/operational_cost_coefficients".into(),
        step.elapsed().as_secs_f64(),
    );
    let step = Instant::now();
    let mut components = model.take_objective_components();
    add_flows_operational_cost(&mut model, &flow_cost, lambda)?;
    add_vintage_flows_operational_cost(&mut model, &vintage_cost, lambda)?;
    add_units_on_operational_cost(&mut model, &units_cost, lambda)?;
    add_start_up_shut_down_operational_cost(&mut model, &startup_cost, lambda)?;
    add_start_up_shut_down_operational_cost(&mut model, &shutdown_cost, lambda)?;
    for (name, costs) in [
        ("flows_operational_cost", &flow_cost),
        ("vintage_flows_operational_cost", &vintage_cost),
        ("units_on_operational_cost", &units_cost),
        ("start_up_operational_cost", &startup_cost),
        ("shut_down_operational_cost", &shutdown_cost),
    ] {
        model.record_objective_component(ObjectiveComponent {
            name: name.into(),
            constant: 0.0,
            weight: 1.0 - lambda,
            terms: costs
                .iter()
                .flat_map(|scenario| {
                    scenario
                        .terms
                        .iter()
                        .map(move |&(id, cost)| (id, cost * scenario.probability))
                })
                .collect(),
        });
    }
    components.extend(model.take_objective_components());
    let total = total_operational_cost_per_scenario([
        &flow_cost,
        &vintage_cost,
        &units_cost,
        &startup_cost,
        &shutdown_cost,
    ])?;
    timings.insert(
        "objective/operational_cost_terms".into(),
        step.elapsed().as_secs_f64(),
    );
    attach!(add_scenario_tail_excess_constraints(connection, &mut model, &risk, &total), "scenario_tail_excess" => ["scenario_tail_excess"]);
    if !risk.threshold.is_empty() {
        model.begin_objective_component("conditional_value_at_risk_term", lambda);
    }
    add_conditional_value_at_risk_term(connection, &mut model, &risk, lambda, alpha)?;
    components.extend(model.take_objective_components());
    connection
        .execute_batch("CREATE OR REPLACE TABLE obj_breakdown (name VARCHAR, value DOUBLE)")?;
    for component in &components {
        connection.execute(
            "INSERT INTO obj_breakdown VALUES (?, NULL)",
            duckdb::params![component.name],
        )?;
    }
    timings.insert("objective_and_risk".into(), start.elapsed().as_secs_f64());
    let start = Instant::now();
    let variable_tables = [
        ("var_flow", flows),
        ("var_vintage_flow", vintage_flows),
        ("var_flows_investment", investments.flows),
        ("var_assets_investment", investments.assets),
        ("var_assets_investment_energy", investments.assets_energy),
        ("var_assets_decommission", decommissions.assets),
        ("var_flows_decommission", decommissions.flows),
        (
            "var_assets_decommission_energy",
            decommissions.assets_energy,
        ),
        ("var_units_on", units_on),
        ("var_start_up", start_up),
        ("var_shut_down", shut_down),
        ("var_electricity_angle", angles),
        ("var_storage_level_intra_rep_period", storage.intra),
        ("var_storage_level_inter_period", storage.inter),
        (
            "var_accumulated_storage_level_intra_rep_period",
            storage.accumulated,
        ),
        (
            "var_max_storage_level_increase_intra_rep_period",
            storage.max_increase,
        ),
        (
            "var_max_storage_level_decrease_intra_rep_period",
            storage.max_decrease,
        ),
        ("var_is_charging", storage.is_charging),
        ("var_value_at_risk_threshold_mu", risk.threshold),
        ("var_tail_excess_slack_xi", risk.tail_excess),
    ]
    .into_iter()
    .map(|(table_name, variables)| VariableTable {
        table_name,
        variables,
    })
    .collect();
    let compiled = CompiledModel {
        model: pool.install(|| model.build())?,
        variable_tables,
        objective_components: components,
        constraint_attachments,
        energy_capacity,
    };
    timings.insert("matrix_finalization".into(), start.elapsed().as_secs_f64());
    Ok((compiled, timings))
}
