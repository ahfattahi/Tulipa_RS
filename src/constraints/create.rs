use duckdb::Connection;

pub fn compute_constraints_indices(connection: &Connection) -> duckdb::Result<()> {
    connection.execute_batch(include_str!("../sql/create-constraints.sql"))
}
