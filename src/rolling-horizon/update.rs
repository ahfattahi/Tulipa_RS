use crate::create_model::CompiledModel;
use crate::solve_model::Solution;
use duckdb::Connection;
use std::collections::BTreeMap;
use std::error::Error;
use std::io;

pub fn update_profiles(
    source: &Connection,
    window: &Connection,
    start: i32,
    length: i32,
) -> Result<(), Box<dyn Error>> {
    crate::rolling_horizon::utils::copy_table(
        source,
        window,
        "profiles_rep_periods",
        "profiles_rep_periods",
    )?;
    window.execute_batch(&format!(
        "CREATE OR REPLACE TABLE profiles_rep_periods AS
         WITH profiles AS (
             SELECT milestone_year, profile_name, rep_period, list(value ORDER BY timestep) AS values
             FROM profiles_rep_periods GROUP BY milestone_year,profile_name,rep_period
         )
         SELECT milestone_year, profile_name, rep_period, CAST(t AS INTEGER) AS timestep,
             values[1+(({start}+t-2)%len(values))] AS value
         FROM profiles, range(1,{length}+1) times(t)",
    ))?;
    Ok(())
}

pub fn update_initial_storage_levels(
    connection: &Connection,
    compiled: &CompiledModel,
    solution: &Solution,
    move_forward: i32,
) -> Result<BTreeMap<(String, i32), f64>, Box<dyn Error>> {
    let mut statement = connection.prepare(
        "SELECT v.asset, v.milestone_year, v.solution, e.id
         FROM var_storage_level_intra_rep_period v
         JOIN expr_available_energy_capacity_aggregated_vintage_method e
             ON v.asset=e.asset AND v.milestone_year=e.milestone_year
         WHERE v.time_block_end=? ORDER BY v.asset,v.milestone_year",
    )?;
    let mut rows = statement.query(duckdb::params![move_forward])?;
    let mut levels = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let asset: String = row.get(0)?;
        let year: i32 = row.get(1)?;
        let value: f64 = row.get(2)?;
        let id: usize = row.get(3)?;
        let expression = id
            .checked_sub(1)
            .and_then(|id| compiled.energy_capacity.get(id))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid rolling storage capacity index",
                )
            })?;
        let mut capacity = expression.constant;
        for &(id, coefficient) in &expression.terms {
            capacity += coefficient
                * solution.primal_columns.get(id.0).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid rolling capacity variable index",
                    )
                })?;
        }
        if !value.is_finite() || !capacity.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "nonfinite rolling storage state",
            )
            .into());
        }
        let initial = if capacity == 0.0 {
            0.0
        } else {
            (value / capacity).clamp(0.0, 1.0)
        };
        if levels.insert((asset, year), initial).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "duplicate rolling storage state",
            )
            .into());
        }
    }
    Ok(levels)
}
