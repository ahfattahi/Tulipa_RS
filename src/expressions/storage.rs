use duckdb::Connection;

use crate::expressions::multi_year::{AffineExpression, MultiYearError, MultiYearExpressions};

fn expression<'a>(
    items: &'a [AffineExpression],
    id: i64,
    table: &'static str,
) -> Result<&'a AffineExpression, MultiYearError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| items.get(n))
        .ok_or(MultiYearError::InvalidIndex { table, id })
}

pub fn add_storage_expressions(
    connection: &Connection,
    availability: &MultiYearExpressions,
) -> Result<Vec<AffineExpression>, MultiYearError> {
    connection.execute_batch(
        "CREATE OR REPLACE TEMP SEQUENCE id START 1;
         CREATE OR REPLACE TABLE expr_available_energy_capacity_aggregated_vintage_method AS
         SELECT nextval('id') AS id, m.asset, m.milestone_year, a.capacity AS capacity_asset,
             a.capacity_storage_energy, a.energy_to_power_ratio, a.storage_method_energy,
             e.initial_storage_units, e.id AS avail_energy_id,
             u.initial_units AS initial_asset_units, u.id AS avail_assets_id
         FROM asset_milestone m
         LEFT JOIN asset a ON m.asset = a.asset
         LEFT JOIN expr_available_energy_units_aggregated_vintage_method e
             ON m.asset = e.asset AND m.milestone_year = e.milestone_year
         LEFT JOIN expr_available_asset_units_aggregated_vintage_method u
             ON m.asset = u.asset AND m.milestone_year = u.milestone_year
         WHERE a.type = 'storage' ORDER BY id",
    )?;
    let mut statement = connection.prepare(
        "SELECT id, capacity_asset, capacity_storage_energy, energy_to_power_ratio,
                storage_method_energy, initial_storage_units, avail_energy_id,
                initial_asset_units, avail_assets_id
         FROM expr_available_energy_capacity_aggregated_vintage_method ORDER BY id",
    )?;
    let mut rows = statement.query([])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(result.len() + 1) {
            return Err(MultiYearError::InvalidIndex {
                table: "expr_available_energy_capacity_aggregated_vintage_method",
                id,
            });
        }
        let capacity_energy: f64 = row.get(2)?;
        let method: String = row.get(4)?;
        let initial_energy: f64 = row.get(5)?;
        let initial_capacity = capacity_energy * initial_energy;
        let (constant, terms) = match method.as_str() {
            "optimize_storage_capacity" => {
                let id: i64 = row.get(6)?;
                let expr = expression(
                    &availability.energy_aggregated,
                    id,
                    "expr_available_energy_units_aggregated_vintage_method",
                )?;
                (
                    initial_capacity + capacity_energy * (expr.constant - initial_energy),
                    expr.terms
                        .iter()
                        .map(|&(v, c)| (v, capacity_energy * c))
                        .collect(),
                )
            }
            "use_fixed_energy_to_power_ratio" => {
                let capacity_asset: f64 = row.get(1)?;
                let ratio: f64 = row.get(3)?;
                let initial_asset: f64 = row.get(7)?;
                let id: i64 = row.get(8)?;
                let expr = expression(
                    &availability.assets_aggregated,
                    id,
                    "expr_available_asset_units_aggregated_vintage_method",
                )?;
                let factor = ratio * capacity_asset;
                (
                    initial_capacity + factor * (expr.constant - initial_asset),
                    expr.terms.iter().map(|&(v, c)| (v, factor * c)).collect(),
                )
            }
            _ => (initial_capacity, Vec::new()),
        };
        if !constant.is_finite()
            || terms
                .iter()
                .any(|(_, coefficient)| !coefficient.is_finite())
        {
            return Err(MultiYearError::NonFiniteConstant);
        }
        result.push(AffineExpression { constant, terms });
    }
    Ok(result)
}
