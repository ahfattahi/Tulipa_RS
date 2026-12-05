use duckdb::Connection;

use crate::constraints::unit_commitment_minimum_up_time::{add_up_time_constraints, UpTimeError};
use crate::matrix::{ModelBuilder, VariableId};

pub fn add_maximum_up_time_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    units_on: &[VariableId],
    start_up: &[VariableId],
) -> Result<Vec<usize>, UpTimeError> {
    add_up_time_constraints(connection, model, units_on, start_up, true)
}
