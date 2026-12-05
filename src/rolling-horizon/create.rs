use crate::input_schemas::schema;
use crate::rolling_horizon::utils::copy_table;
use duckdb::Connection;
use std::error::Error;

pub fn create_window_connection(
    source: &Connection,
    length: i32,
) -> Result<Connection, Box<dyn Error>> {
    let target = Connection::open_in_memory()?;
    for table in schema()?.keys() {
        copy_table(source, &target, table, table)?;
    }
    target.execute(
        "UPDATE rep_periods_data SET num_timesteps=?",
        duckdb::params![length],
    )?;
    Ok(target)
}

pub fn create_initial_storage_parameters(connection: &Connection) -> Result<(), Box<dyn Error>> {
    connection.execute_batch(
        "CREATE OR REPLACE TABLE param_initial_storage_level AS
         SELECT row_number() OVER (ORDER BY v.id) AS id, v.asset, v.milestone_year,
             v.rep_period, v.id AS var_storage_id, e.id AS available_energy_capacity_id,
             a.initial_storage_level AS original_value
         FROM var_storage_level_intra_rep_period v
         LEFT JOIN asset_milestone a ON v.asset=a.asset AND v.milestone_year=a.milestone_year
         LEFT JOIN expr_available_energy_capacity_aggregated_vintage_method e
             ON v.asset=e.asset AND v.milestone_year=e.milestone_year
         WHERE v.time_block_start=1",
    )?;
    Ok(())
}
