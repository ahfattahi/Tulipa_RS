use std::collections::BTreeMap;
use std::fmt;

use duckdb::Connection;

use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};
use crate::model_preparation::{
    flow_expressions, FlowExpressionError, FlowExpressionMode, ProfileError, RepPeriodProfiles,
};

#[derive(Debug)]
pub enum StorageError {
    Database(duckdb::Error),
    Model(ModelError),
    Profile(ProfileError),
    FlowExpression(FlowExpressionError),
    InvalidIndex { table: &'static str, id: i64 },
}
impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::Profile(error) => write!(f, "{error}"),
            Self::FlowExpression(error) => write!(f, "{error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}
impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::Profile(error) => Some(error),
            Self::FlowExpression(error) => Some(error),
            _ => None,
        }
    }
}
impl From<duckdb::Error> for StorageError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for StorageError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}
impl From<ProfileError> for StorageError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}
impl From<FlowExpressionError> for StorageError {
    fn from(error: FlowExpressionError) -> Self {
        Self::FlowExpression(error)
    }
}
fn index(id: i64, length: usize, table: &'static str) -> Result<usize, StorageError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < length)
        .ok_or(StorageError::InvalidIndex { table, id })
}

#[derive(Clone, Copy)]
pub enum StorageLevelBound {
    Minimum,
    Maximum,
}

pub fn add_intra_period_storage_balances(
    connection: &Connection,
    model: &mut ModelBuilder,
    levels: &[VariableId],
    flows: &[VariableId],
    capacity: &[AffineExpression],
) -> Result<Vec<usize>, StorageError> {
    add_intra_period_storage_equations(connection, model, levels, flows, capacity, false, None)
}

pub(crate) fn add_rolling_intra_period_storage_balances(
    connection: &Connection,
    model: &mut ModelBuilder,
    levels: &[VariableId],
    flows: &[VariableId],
    capacity: &[AffineExpression],
    initial: Option<&BTreeMap<(String, i32), f64>>,
) -> Result<Vec<usize>, StorageError> {
    add_intra_period_storage_equations(connection, model, levels, flows, capacity, false, initial)
}

pub fn add_accumulated_storage_balances(
    connection: &Connection,
    model: &mut ModelBuilder,
    levels: &[VariableId],
    flows: &[VariableId],
) -> Result<Vec<usize>, StorageError> {
    add_intra_period_storage_equations(connection, model, levels, flows, &[], true, None)
}

fn add_intra_period_storage_equations(
    connection: &Connection,
    model: &mut ModelBuilder,
    levels: &[VariableId],
    flows: &[VariableId],
    capacity: &[AffineExpression],
    accumulated: bool,
    initial_overrides: Option<&BTreeMap<(String, i32), f64>>,
) -> Result<Vec<usize>, StorageError> {
    let (table, name, variable_table, mode) = if accumulated {
        (
            "cons_accumulated_storage_intra_period",
            "accumulated_storage_intra_period",
            "var_accumulated_storage_level_intra_rep_period",
            FlowExpressionMode::AccumulatedStorage,
        )
    } else {
        (
            "cons_balance_storage_rep_period",
            "balance_storage_rep_period",
            "var_storage_level_intra_rep_period",
            FlowExpressionMode::Storage,
        )
    };
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut statement = connection.prepare(&format!(
        "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                c.time_block_end,
                LAG(c.id) OVER (PARTITION BY c.asset, c.milestone_year, c.rep_period ORDER BY c.time_block_start),
                LAST_VALUE(c.id) OVER (PARTITION BY c.asset, c.milestone_year, c.rep_period ORDER BY c.time_block_start ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING),
                ac.storage_loss_from_stored_energy, ac.storage_charging_efficiency,
                ac.storage_discharging_efficiency, m.initial_storage_level, m.storage_inflows,
                p.profile_name, e.id
         FROM {table} c
         LEFT JOIN asset_commission ac ON c.asset = ac.asset AND c.milestone_year = ac.commission_year
         LEFT JOIN asset_milestone m ON c.asset = m.asset AND c.milestone_year = m.milestone_year
         LEFT JOIN expr_available_energy_capacity_aggregated_vintage_method e ON c.asset = e.asset AND c.milestone_year = e.milestone_year
         LEFT JOIN assets_profiles p ON c.asset = p.asset AND c.milestone_year = p.commission_year AND p.profile_type = 'inflows'
         ORDER BY c.id"
    ))?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    let mut efficiencies = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(StorageError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let previous: Option<i64> = row.get(6)?;
        let cycle: i64 = row.get(7)?;
        let loss: f64 = row.get(8)?;
        let charging: f64 = row.get(9)?;
        let discharging: f64 = row.get(10)?;
        let initial: Option<f64> = initial_overrides
            .and_then(|overrides| overrides.get(&(asset.clone(), year)))
            .copied()
            .or(row.get(11)?);
        let inflows: f64 = row.get(12)?;
        let profile: Option<String> = row.get(13)?;
        let capacity_id: i64 = row.get(14)?;
        let mut rhs =
            profiles.sum_or_default(profile.as_deref(), year, period, start, end, 0.0)? * inflows;
        let level = levels[index(id, levels.len(), variable_table)?];
        let mut terms = vec![(level, 1.0)];
        if !accumulated && start == 1 && initial.is_some() {
            let initial = initial.unwrap();
            let expression = &capacity[index(
                capacity_id,
                capacity.len(),
                "expr_available_energy_capacity_aggregated_vintage_method",
            )?];
            rhs += initial * expression.constant;
            terms.extend(
                expression
                    .terms
                    .iter()
                    .map(|&(variable, coefficient)| (variable, -initial * coefficient)),
            );
        } else if !accumulated || start != 1 {
            let previous = if start > 1 {
                previous.ok_or(StorageError::InvalidIndex { table, id })?
            } else {
                cycle
            };
            let previous = levels[index(previous, levels.len(), variable_table)?];
            let duration = end
                .checked_sub(start)
                .and_then(|n| n.checked_add(1))
                .ok_or(StorageError::InvalidIndex { table, id })?;
            let factor = if loss > 0.0 {
                (1.0 - loss).powi(duration)
            } else {
                1.0
            };
            terms.push((previous, -factor));
        }
        if !rhs.is_finite()
            || !loss.is_finite()
            || !charging.is_finite()
            || !discharging.is_finite()
            || discharging == 0.0
        {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        pending.push((
            Constraint {
                name: format!("{name}[{asset},{year},{period},{start}:{end}]"),
                lower: rhs,
                upper: rhs,
            },
            terms,
        ));
        efficiencies.push((charging, discharging));
    }
    let expressions = flow_expressions(connection, pending.len(), flows, mode)?;
    for (i, (_, terms)) in pending.iter_mut().enumerate() {
        let (charging, discharging) = efficiencies[i];
        terms.extend(
            expressions.incoming[i]
                .iter()
                .map(|&(variable, coefficient)| (variable, -charging * coefficient)),
        );
        terms.extend(
            expressions.outgoing[i]
                .iter()
                .map(|&(variable, coefficient)| (variable, coefficient / discharging)),
        );
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_inter_period_storage_balances(
    connection: &Connection,
    model: &mut ModelBuilder,
    levels: &[VariableId],
    accumulated: &[VariableId],
    capacity: &[AffineExpression],
) -> Result<Vec<usize>, StorageError> {
    let table = "cons_balance_storage_inter_period";
    let mut statement = connection.prepare(
        "WITH duration AS (
             SELECT c.id, SUM(t.num_timesteps) AS duration
             FROM cons_balance_storage_inter_period c LEFT JOIN timeframe_data t
               ON c.milestone_year = t.milestone_year AND t.period BETWEEN c.period_block_start AND c.period_block_end
             GROUP BY c.id
         )
         SELECT c.id, c.asset, c.milestone_year, c.scenario, c.period_block_start, c.period_block_end,
                LAG(c.id) OVER (PARTITION BY c.asset, c.milestone_year, c.scenario ORDER BY c.period_block_start),
                LAST_VALUE(c.id) OVER (PARTITION BY c.asset, c.milestone_year, c.scenario ORDER BY c.period_block_start ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING),
                ac.storage_loss_from_stored_energy, m.initial_storage_level, e.id, duration.duration::BIGINT
         FROM cons_balance_storage_inter_period c
         LEFT JOIN asset_commission ac ON c.asset = ac.asset AND c.milestone_year = ac.commission_year
         LEFT JOIN asset_milestone m ON c.asset = m.asset AND c.milestone_year = m.milestone_year
         LEFT JOIN expr_available_energy_capacity_aggregated_vintage_method e ON c.asset = e.asset AND c.milestone_year = e.milestone_year
         LEFT JOIN duration ON c.id = duration.id
         ORDER BY c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(StorageError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let scenario: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let previous: Option<i64> = row.get(6)?;
        let cycle: i64 = row.get(7)?;
        let loss: f64 = row.get(8)?;
        let initial: Option<f64> = row.get(9)?;
        let capacity_id: i64 = row.get(10)?;
        let duration: i64 = row.get(11)?;
        let exponent =
            i32::try_from(duration).map_err(|_| StorageError::InvalidIndex { table, id })?;
        let factor = if loss > 0.0 {
            (1.0 - loss).powi(exponent)
        } else {
            1.0
        };
        if !loss.is_finite() || !factor.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        let mut terms = vec![(
            levels[index(id, levels.len(), "var_storage_level_inter_period")?],
            1.0,
        )];
        let mut rhs = 0.0;
        if start == 1 && initial.is_some() {
            let initial = initial.unwrap() * factor;
            let expression = &capacity[index(
                capacity_id,
                capacity.len(),
                "expr_available_energy_capacity_aggregated_vintage_method",
            )?];
            rhs = initial * expression.constant;
            terms.extend(
                expression
                    .terms
                    .iter()
                    .map(|&(variable, coefficient)| (variable, -initial * coefficient)),
            );
        } else {
            let previous = if start > 1 {
                previous.ok_or(StorageError::InvalidIndex { table, id })?
            } else {
                cycle
            };
            terms.push((
                levels[index(previous, levels.len(), "var_storage_level_inter_period")?],
                -factor,
            ));
        }
        if !rhs.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        pending.push((
            Constraint {
                name: format!(
                    "balance_storage_inter_period[{asset},{year},{scenario},{start}:{end}]"
                ),
                lower: rhs,
                upper: rhs,
            },
            terms,
        ));
    }
    let mut statement = connection.prepare(
        "WITH last_var AS (
             SELECT asset, milestone_year, rep_period, MAX(id) AS id
             FROM var_accumulated_storage_level_intra_rep_period
             GROUP BY asset, milestone_year, rep_period
         )
         SELECT c.id, v.id, SUM(m.weight)
         FROM cons_balance_storage_inter_period c
         JOIN rep_periods_mapping m ON c.milestone_year = m.milestone_year AND c.scenario = m.scenario
             AND m.period BETWEEN c.period_block_start AND c.period_block_end
         JOIN last_var v ON c.asset = v.asset AND c.milestone_year = v.milestone_year AND m.rep_period = v.rep_period
         GROUP BY c.id, v.id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let row_id: i64 = row.get(0)?;
        let variable_id: i64 = row.get(1)?;
        let weight: f64 = row.get(2)?;
        if !weight.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        let row = index(row_id, pending.len(), table)?;
        let variable = accumulated[index(
            variable_id,
            accumulated.len(),
            "var_accumulated_storage_level_intra_rep_period",
        )?];
        pending[row].1.push((variable, -weight));
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_inter_period_storage_level_bounds(
    connection: &Connection,
    model: &mut ModelBuilder,
    levels: &[VariableId],
    extrema: &[VariableId],
    capacity: &[AffineExpression],
    bound: StorageLevelBound,
) -> Result<Vec<usize>, StorageError> {
    let (table, profile_type, default, extrema_table) = match bound {
        StorageLevelBound::Minimum => (
            "cons_min_storage_level_inter_period_limit",
            "min_storage_level",
            0.0,
            "var_max_storage_level_decrease_intra_rep_period",
        ),
        StorageLevelBound::Maximum => (
            "cons_max_storage_level_inter_period_limit",
            "max_storage_level",
            1.0,
            "var_max_storage_level_increase_intra_rep_period",
        ),
    };
    let profiles = RepPeriodProfiles::load_timeframe(connection)?;
    let query = format!(
        "WITH neighbors AS (
             SELECT id,
                 LAG(id) OVER (PARTITION BY asset, milestone_year, scenario ORDER BY period_block_start) AS previous_id,
                 LAST_VALUE(id) OVER (PARTITION BY asset, milestone_year, scenario ORDER BY period_block_start ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING) AS cycle_id
             FROM var_storage_level_inter_period
         ), duration AS (
             SELECT c.id, SUM(t.num_timesteps)::BIGINT AS duration FROM {table} c
             LEFT JOIN timeframe_data t ON c.milestone_year = t.milestone_year AND t.period BETWEEN c.period_block_start AND c.period_block_end
             GROUP BY c.id
         )
         SELECT c.id, c.asset, c.milestone_year, c.scenario, c.period_block_start, c.period_block_end,
                c.storage_level_id, c.inter_period_storage_level_bounds, neighbors.previous_id, neighbors.cycle_id,
                ac.storage_loss_from_stored_energy, m.initial_storage_level, e.id, p.profile_name, duration.duration
         FROM {table} c
         LEFT JOIN neighbors ON c.storage_level_id = neighbors.id
         LEFT JOIN asset_commission ac ON c.asset = ac.asset AND c.milestone_year = ac.commission_year
         LEFT JOIN asset_milestone m ON c.asset = m.asset AND c.milestone_year = m.milestone_year
         LEFT JOIN expr_available_energy_capacity_aggregated_vintage_method e ON c.asset = e.asset AND c.milestone_year = e.milestone_year
         LEFT JOIN assets_timeframe_profiles p ON c.asset = p.asset AND c.milestone_year = p.milestone_year AND c.scenario = p.scenario AND p.profile_type = '{profile_type}'
         LEFT JOIN duration ON c.id = duration.id
         ORDER BY c.id"
    );
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(StorageError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let scenario: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let level_id: i64 = row.get(6)?;
        let conservative = row.get::<_, String>(7)? == "inter_and_intra_rep_period";
        let previous: Option<i64> = row.get(8)?;
        let cycle: i64 = row.get(9)?;
        let loss: f64 = row.get(10)?;
        let initial: Option<f64> = row.get(11)?;
        let capacity_id: i64 = row.get(12)?;
        let profile: Option<String> = row.get(13)?;
        let duration: i64 = row.get(14)?;
        let is_minimum = matches!(bound, StorageLevelBound::Minimum);
        let profile_factor = if conservative {
            profiles.extremum_or_default(
                profile.as_deref(),
                year,
                scenario,
                start,
                end,
                default,
                is_minimum,
            )?
        } else {
            profiles.mean_or_default(profile.as_deref(), year, scenario, start, end, default)?
        };
        let expression = &capacity[index(
            capacity_id,
            capacity.len(),
            "expr_available_energy_capacity_aggregated_vintage_method",
        )?];
        let mut terms = Vec::new();
        let mut capacity_factor = -profile_factor;
        if conservative {
            let loss_factor = if is_minimum {
                (1.0 - loss).powi(
                    i32::try_from(duration)
                        .map_err(|_| StorageError::InvalidIndex { table, id })?,
                )
            } else {
                1.0 - loss
            };
            if !loss_factor.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            if start == 1 && initial.is_some() {
                capacity_factor += loss_factor * initial.unwrap();
            } else {
                let previous = if start > 1 {
                    previous.ok_or(StorageError::InvalidIndex { table, id })?
                } else {
                    cycle
                };
                terms.push((
                    levels[index(previous, levels.len(), "var_storage_level_inter_period")?],
                    loss_factor,
                ));
            }
        } else {
            terms.push((
                levels[index(level_id, levels.len(), "var_storage_level_inter_period")?],
                1.0,
            ));
        }
        let rhs = -capacity_factor * expression.constant;
        if !profile_factor.is_finite() || !rhs.is_finite() || !capacity_factor.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        terms.extend(
            expression
                .terms
                .iter()
                .map(|&(variable, coefficient)| (variable, capacity_factor * coefficient)),
        );
        let (lower, upper) = if is_minimum {
            (rhs, f64::INFINITY)
        } else {
            (f64::NEG_INFINITY, rhs)
        };
        pending.push((
            Constraint {
                name: format!(
                    "{}[{asset},{year},{scenario},{start}:{end}]",
                    &table["cons_".len()..]
                ),
                lower,
                upper,
            },
            terms,
        ));
    }
    let query = format!(
        "SELECT c.id, v.id, SUM(m.weight)
         FROM {table} c
         JOIN rep_periods_mapping m ON c.milestone_year = m.milestone_year AND c.scenario = m.scenario
             AND m.period BETWEEN c.period_block_start AND c.period_block_end
         JOIN {extrema_table} v ON c.asset = v.asset AND c.milestone_year = v.milestone_year AND m.rep_period = v.rep_period
         WHERE c.inter_period_storage_level_bounds = 'inter_and_intra_rep_period'
         GROUP BY c.id, v.id"
    );
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let row_id: i64 = row.get(0)?;
        let variable_id: i64 = row.get(1)?;
        let weight: f64 = row.get(2)?;
        if !weight.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        let row = index(row_id, pending.len(), table)?;
        let variable = extrema[index(variable_id, extrema.len(), extrema_table)?];
        pending[row].1.push((
            variable,
            if matches!(bound, StorageLevelBound::Minimum) {
                -weight
            } else {
                weight
            },
        ));
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_storage_cycling_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    intra: &[VariableId],
    inter: &[VariableId],
    capacity: &[AffineExpression],
) -> Result<Vec<usize>, StorageError> {
    let mut pending = Vec::new();
    for (period_kind, period_column, start_column, levels, variable_table) in [
        (
            "intra_rep_period",
            "rep_period",
            "time_block_start",
            intra,
            "var_storage_level_intra_rep_period",
        ),
        (
            "inter_period",
            "scenario",
            "period_block_start",
            inter,
            "var_storage_level_inter_period",
        ),
    ] {
        let query = format!(
            "SELECT ARG_MAX(v.id, v.{start_column}), v.asset, v.milestone_year, v.{period_column},
                    ANY_VALUE(m.initial_storage_level), ANY_VALUE(e.id)
             FROM {variable_table} v
             LEFT JOIN asset_milestone m ON v.asset = m.asset AND v.milestone_year = m.milestone_year
             LEFT JOIN expr_available_energy_capacity_aggregated_vintage_method e
                 ON v.asset = e.asset AND v.milestone_year = e.milestone_year
             WHERE m.initial_storage_level > 0
             GROUP BY v.asset, v.milestone_year, v.{period_column}
             ORDER BY v.asset, v.milestone_year, v.{period_column}"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let level = levels[index(row.get(0)?, levels.len(), variable_table)?];
            let asset: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let period: i32 = row.get(3)?;
            let initial: f64 = row.get(4)?;
            let expression = &capacity[index(
                row.get(5)?,
                capacity.len(),
                "expr_available_energy_capacity_aggregated_vintage_method",
            )?];
            let rhs = initial * expression.constant;
            if !initial.is_finite() || !rhs.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            let mut terms = vec![(level, 1.0)];
            terms.extend(
                expression
                    .terms
                    .iter()
                    .map(|&(variable, coefficient)| (variable, -initial * coefficient)),
            );
            pending.push((
                Constraint {
                    name: format!("cycling_condition_{period_kind}[{asset},{year},{period}]"),
                    lower: rhs,
                    upper: f64::INFINITY,
                },
                terms,
            ));
        }
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_accumulated_storage_extrema_bounds(
    connection: &Connection,
    model: &mut ModelBuilder,
    levels: &[VariableId],
    increases: &[VariableId],
    decreases: &[VariableId],
) -> Result<Vec<usize>, StorageError> {
    let table = "cons_storage_level_intra_rep_period_bounds";
    let mut statement = connection.prepare(
        "SELECT id, asset, milestone_year, rep_period, time_block_start, time_block_end,
                accumulated_storage_level_id, max_storage_level_increase_id, max_storage_level_decrease_id
         FROM cons_storage_level_intra_rep_period_bounds ORDER BY id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        count += 1;
        if usize::try_from(id).ok() != Some(count) {
            return Err(StorageError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let level = levels[index(
            row.get(6)?,
            levels.len(),
            "var_accumulated_storage_level_intra_rep_period",
        )?];
        let increase = increases[index(
            row.get(7)?,
            increases.len(),
            "var_max_storage_level_increase_intra_rep_period",
        )?];
        let decrease = decreases[index(
            row.get(8)?,
            decreases.len(),
            "var_max_storage_level_decrease_intra_rep_period",
        )?];
        for (kind, extremum, coefficient) in
            [("increase", increase, 1.0), ("decrease", decrease, -1.0)]
        {
            pending.push((
                Constraint {
                    name: format!("max_storage_level_{kind}_intra_rep_period_limit[{asset},{year},{period},{start}:{end}]"),
                    lower: f64::NEG_INFINITY,
                    upper: 0.0,
                },
                vec![(level, coefficient), (extremum, -1.0)],
            ));
        }
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_intra_period_storage_level_bounds(
    connection: &Connection,
    model: &mut ModelBuilder,
    levels: &[VariableId],
    capacity: &[AffineExpression],
    bound: StorageLevelBound,
) -> Result<Vec<usize>, StorageError> {
    let (table, profile_type, default) = match bound {
        StorageLevelBound::Minimum => (
            "cons_min_storage_level_intra_rep_period_limit",
            "min_storage_level",
            0.0,
        ),
        StorageLevelBound::Maximum => (
            "cons_max_storage_level_intra_rep_period_limit",
            "max_storage_level",
            1.0,
        ),
    };
    let profiles = RepPeriodProfiles::load(connection)?;
    let query = format!(
        "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                c.time_block_end, c.storage_level_id, e.id, p.profile_name
         FROM {table} c
         LEFT JOIN expr_available_energy_capacity_aggregated_vintage_method e
           ON c.asset = e.asset AND c.milestone_year = e.milestone_year
         LEFT JOIN assets_profiles p ON c.asset = p.asset AND c.milestone_year = p.commission_year
           AND p.profile_type = '{profile_type}'
         ORDER BY c.id"
    );
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(StorageError::InvalidIndex { table, id });
        }

        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let storage_id: i64 = row.get(6)?;
        let capacity_id: i64 = row.get(7)?;
        let profile: Option<String> = row.get(8)?;
        let level = levels[index(
            storage_id,
            levels.len(),
            "var_storage_level_intra_rep_period",
        )?];
        let expression = &capacity[index(
            capacity_id,
            capacity.len(),
            "expr_available_energy_capacity_aggregated_vintage_method",
        )?];
        let factor =
            profiles.mean_or_default(profile.as_deref(), year, period, start, end, default)?;
        let rhs = factor * expression.constant;
        if !factor.is_finite() || !rhs.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        let mut terms = vec![(level, 1.0)];
        terms.extend(
            expression
                .terms
                .iter()
                .map(|&(variable, coefficient)| (variable, -factor * coefficient)),
        );
        let (lower, upper) = match bound {
            StorageLevelBound::Minimum => (rhs, f64::INFINITY),
            StorageLevelBound::Maximum => (f64::NEG_INFINITY, rhs),
        };
        pending.push((
            Constraint {
                name: format!(
                    "{}[{asset},{year},{period},{start}:{end}]",
                    &table["cons_".len()..]
                ),
                lower,
                upper,
            },
            terms,
        ));
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}
