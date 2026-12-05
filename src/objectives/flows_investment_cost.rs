use crate::matrix::{ModelBuilder, VariableId};
use crate::objectives::create::{add_costs, ObjectiveError};
use duckdb::Connection;

pub fn add_flows_investment_cost(
    connection: &Connection,
    model: &mut ModelBuilder,
    variables: &[VariableId],
) -> Result<(), ObjectiveError> {
    add_costs(connection, model, variables,
        "SELECT var.id, obj.weight_for_flow_investment_discount * obj.investment_cost * obj.capacity AS cost
         FROM var_flows_investment AS var LEFT JOIN t_objective_flows AS obj
          ON var.from_asset = obj.from_asset AND var.to_asset = obj.to_asset
         AND var.milestone_year = obj.milestone_year ORDER BY var.id")
}
