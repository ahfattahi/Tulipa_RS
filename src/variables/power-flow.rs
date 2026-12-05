use duckdb::Connection;

use crate::matrix::{ModelBuilder, VariableId};
use crate::variables::create::{add_variables, read_time_block_variables, VariableError};

pub fn add_power_flow_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<Vec<VariableId>, VariableError> {
    add_variables(
        model,
        read_time_block_variables(
            connection,
            "var_electricity_angle",
            "electricity_angle",
            false,
            f64::NEG_INFINITY,
        )?,
    )
}
