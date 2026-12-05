use crate::expressions::multi_year::AffineExpression;
use crate::matrix::ModelBuilder;
use crate::objectives::create::{add_expression_costs, ObjectiveError};
use duckdb::Connection;

pub fn add_storage_assets_energy_fixed_cost(
    connection: &Connection,
    model: &mut ModelBuilder,
    expressions: &[AffineExpression],
) -> Result<(), ObjectiveError> {
    add_expression_costs(connection, model, &[expressions],
        "SELECT expr.id, obj.weight_for_operation_discounts * commission.fixed_cost_storage_energy * obj.capacity_storage_energy
         FROM expr_available_energy_units_aggregated_vintage_method expr
         LEFT JOIN asset_commission commission ON expr.asset = commission.asset AND expr.commission_year = commission.commission_year
         LEFT JOIN t_objective_assets obj ON expr.asset = obj.asset AND expr.milestone_year = obj.milestone_year
         ORDER BY expr.id")
}
