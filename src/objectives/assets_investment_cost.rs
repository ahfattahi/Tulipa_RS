use crate::matrix::{ModelBuilder, VariableId};
use crate::objectives::create::{add_costs, ObjectiveError};
use duckdb::Connection;

pub fn add_assets_investment_cost(
    connection: &Connection,
    model: &mut ModelBuilder,
    variables: &[VariableId],
) -> Result<(), ObjectiveError> {
    add_costs(connection, model, variables,
        "SELECT var.id, obj.weight_for_asset_investment_discount * obj.investment_cost * obj.capacity AS cost
         FROM var_assets_investment AS var LEFT JOIN t_objective_assets AS obj
          ON var.asset = obj.asset AND var.milestone_year = obj.milestone_year ORDER BY var.id")
}
