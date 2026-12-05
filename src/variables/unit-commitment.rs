use duckdb::Connection;

use crate::matrix::{ModelBuilder, VariableId};
use crate::variables::create::{add_variables, read_time_block_variables, VariableError};

pub fn add_unit_commitment_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<Vec<VariableId>, VariableError> {
    add_variables(
        model,
        read_time_block_variables(connection, "var_units_on", "units_on", true, 0.0)?,
    )
}

pub fn add_start_up_and_shut_down_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<(Vec<VariableId>, Vec<VariableId>), VariableError> {
    let start = read_time_block_variables(connection, "var_start_up", "start_up", true, 0.0)?;
    let shut = read_time_block_variables(connection, "var_shut_down", "shut_down", true, 0.0)?;
    Ok((add_variables(model, start)?, add_variables(model, shut)?))
}
