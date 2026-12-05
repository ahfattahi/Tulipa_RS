use std::collections::HashMap;
use std::fmt;

use duckdb::Connection;

use crate::matrix::VariableId;
use crate::model_preparation::{ProfileError, RepPeriodProfiles};

#[derive(Debug)]
pub enum OperationalCostError {
    Database(duckdb::Error),
    Profile(ProfileError),
    InvalidVariableIndex { table: &'static str, id: i64 },
    InvalidScenario(i32),
    NonFiniteCoefficient,
}

impl fmt::Display for OperationalCostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Profile(error) => write!(f, "{error}"),
            Self::InvalidVariableIndex { table, id } => write!(f, "invalid {table} index {id}"),
            Self::InvalidScenario(id) => write!(f, "duplicate or invalid scenario {id}"),
            Self::NonFiniteCoefficient => write!(f, "operational cost coefficient must be finite"),
        }
    }
}

impl std::error::Error for OperationalCostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Profile(error) => Some(error),
            _ => None,
        }
    }
}

impl From<duckdb::Error> for OperationalCostError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ProfileError> for OperationalCostError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}

#[derive(Debug)]
pub struct ScenarioCost {
    pub scenario: i32,
    pub probability: f64,
    pub terms: Vec<(VariableId, f64)>,
}

/// Mirrors upstream `_create_scenario_cost_expression!`: one `expr_<name>` row
/// per scenario, so the expression indices are visible in the database.
fn scenario_costs(
    connection: &Connection,
    expr_name: &str,
) -> Result<(Vec<ScenarioCost>, HashMap<i32, usize>), OperationalCostError> {
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TABLE expr_{expr_name} AS
         SELECT ROW_NUMBER() OVER (ORDER BY scenario) AS id, scenario, probability
         FROM stochastic_scenario ORDER BY scenario"
    ))?;
    let mut scenarios = Vec::new();
    let mut positions = HashMap::new();
    {
        let mut statement = connection
            .prepare("SELECT scenario, probability FROM stochastic_scenario ORDER BY scenario")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let scenario: i32 = row.get(0)?;
            let probability: f64 = row.get(1)?;
            if !probability.is_finite() || positions.insert(scenario, scenarios.len()).is_some() {
                return Err(OperationalCostError::InvalidScenario(scenario));
            }
            scenarios.push(ScenarioCost {
                scenario,
                probability,
                terms: Vec::new(),
            });
        }
    }
    Ok((scenarios, positions))
}

fn variable_id(
    variables: &[VariableId],
    table: &'static str,
    id: i64,
) -> Result<VariableId, OperationalCostError> {
    let index = id
        .checked_sub(1)
        .and_then(|id| usize::try_from(id).ok())
        .filter(|&index| index < variables.len())
        .ok_or(OperationalCostError::InvalidVariableIndex { table, id })?;
    Ok(variables[index])
}

/// Flow costs before probability weighting, for reuse in the objective and CVaR.
pub fn flow_operational_costs(
    connection: &Connection,
    flows: &[VariableId],
) -> Result<Vec<ScenarioCost>, OperationalCostError> {
    let profiles = RepPeriodProfiles::load(connection)?;
    let (mut scenarios, positions) =
        scenario_costs(connection, "flows_operational_cost_per_scenario")?;
    let mut statement = connection.prepare(
        "WITH rp_weight AS (
            SELECT milestone_year, rep_period, scenario, SUM(weight) AS total_weight
            FROM rep_periods_mapping GROUP BY milestone_year, rep_period, scenario
         ), rp_res AS (
            SELECT milestone_year, rep_period, ANY_VALUE(resolution) AS resolution
            FROM rep_periods_data GROUP BY milestone_year, rep_period
         )
         SELECT w.scenario, v.id, v.milestone_year, v.rep_period,
                v.time_block_start, v.time_block_end, p.profile_name,
                o.weight_for_operation_discounts * w.total_weight * r.resolution,
                o.total_variable_cost, o.commodity_price, o.producer_efficiency, o.operational_cost
         FROM var_flow v
         LEFT JOIN t_objective_flows o ON v.from_asset = o.from_asset
           AND v.to_asset = o.to_asset AND v.milestone_year = o.milestone_year
         LEFT JOIN rp_weight w ON v.milestone_year = w.milestone_year AND v.rep_period = w.rep_period
         LEFT JOIN rp_res r ON v.milestone_year = r.milestone_year AND v.rep_period = r.rep_period
         LEFT JOIN asset a ON a.asset = v.from_asset
         LEFT JOIN flows_profiles p ON p.from_asset = v.from_asset AND p.to_asset = v.to_asset
           AND p.milestone_year = v.milestone_year AND p.profile_type = 'commodity_price'
         INNER JOIN stochastic_scenario s ON s.scenario = w.scenario
         WHERE a.vintage_method != 'compact_efficiencies'
         ORDER BY w.scenario, v.id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let scenario: i32 = row.get(0)?;
        let id: i64 = row.get(1)?;
        let variable = variable_id(flows, "var_flow", id)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let profile: Option<String> = row.get(6)?;
        let multiplier: f64 = row.get(7)?;
        let duration = f64::from(end) - f64::from(start) + 1.0;
        let cost = if let Some(name) = profile.as_deref() {
            let mean = profiles.mean_or_default(Some(name), year, period, start, end, 1.0)?;
            let price: f64 = row.get(9)?;
            let efficiency: f64 = row.get(10)?;
            let operational: f64 = row.get(11)?;
            multiplier * (price * mean / efficiency + operational) * duration
        } else {
            let total_cost: f64 = row.get(8)?;
            multiplier * total_cost * duration
        };
        if !cost.is_finite() {
            return Err(OperationalCostError::NonFiniteCoefficient);
        }
        let position = positions[&scenario];
        scenarios[position].terms.push((variable, cost));
    }
    Ok(scenarios)
}

#[derive(Clone, Copy)]
pub enum OtherOperationalCost {
    VintageFlow,
    UnitsOn,
    StartUp,
    ShutDown,
}

pub fn other_operational_costs(
    connection: &Connection,
    variables: &[VariableId],
    family: OtherOperationalCost,
) -> Result<Vec<ScenarioCost>, OperationalCostError> {
    let (table, source) = match family {
        OtherOperationalCost::VintageFlow => ("var_vintage_flow", "
            FROM var_vintage_flow v
            LEFT JOIN (
                SELECT from_asset, to_asset, milestone_year, commission_year,
                       ANY_VALUE(weight_for_operation_discounts) AS discount,
                       ANY_VALUE(total_variable_cost) AS cost
                FROM t_objective_vintage_flows
                GROUP BY from_asset, to_asset, milestone_year, commission_year
            ) o ON v.from_asset = o.from_asset AND v.to_asset = o.to_asset
              AND v.milestone_year = o.milestone_year AND v.commission_year = o.commission_year
            LEFT JOIN rp_weight w ON v.milestone_year = w.milestone_year AND v.rep_period = w.rep_period
            LEFT JOIN rp_res r ON v.milestone_year = r.milestone_year AND v.rep_period = r.rep_period
            INNER JOIN stochastic_scenario s ON s.scenario = w.scenario
        "),
        OtherOperationalCost::UnitsOn => ("var_units_on", "
            FROM var_units_on v
            LEFT JOIN t_objective_assets o ON v.asset = o.asset AND v.milestone_year = o.milestone_year
            LEFT JOIN rp_weight w ON v.milestone_year = w.milestone_year AND v.rep_period = w.rep_period
            LEFT JOIN rp_res r ON v.milestone_year = r.milestone_year AND v.rep_period = r.rep_period
            INNER JOIN stochastic_scenario s ON s.scenario = w.scenario
            WHERE o.units_on_cost IS NOT NULL
        "),
        OtherOperationalCost::StartUp => ("var_start_up", "
            FROM var_start_up v
            INNER JOIN t_objective_assets o ON v.asset = o.asset AND v.milestone_year = o.milestone_year
            INNER JOIN rp_weight w ON v.milestone_year = w.milestone_year AND v.rep_period = w.rep_period
            INNER JOIN stochastic_scenario s ON s.scenario = w.scenario
            WHERE o.start_up_cost IS NOT NULL AND v.time_block_start > 1
        "),
        OtherOperationalCost::ShutDown => ("var_shut_down", "
            FROM var_shut_down v
            INNER JOIN t_objective_assets o ON v.asset = o.asset AND v.milestone_year = o.milestone_year
            INNER JOIN rp_weight w ON v.milestone_year = w.milestone_year AND v.rep_period = w.rep_period
            INNER JOIN stochastic_scenario s ON s.scenario = w.scenario
            WHERE o.shut_down_cost IS NOT NULL AND v.time_block_start > 1
        "),
    };
    let cost = match family {
        OtherOperationalCost::VintageFlow => "o.discount * w.total_weight * r.resolution * (v.time_block_end - v.time_block_start + 1) * o.cost",
        OtherOperationalCost::UnitsOn => "o.weight_for_operation_discounts * w.total_weight * r.resolution * (v.time_block_end - v.time_block_start + 1) * o.units_on_cost",
        OtherOperationalCost::StartUp => "o.start_up_cost * o.weight_for_operation_discounts * w.total_weight",
        OtherOperationalCost::ShutDown => "o.shut_down_cost * o.weight_for_operation_discounts * w.total_weight",
    };
    let query = format!(
        "WITH rp_weight AS (
        SELECT milestone_year, rep_period, scenario, SUM(weight) AS total_weight
        FROM rep_periods_mapping GROUP BY milestone_year, rep_period, scenario
    ), rp_res AS (
        SELECT milestone_year, rep_period, ANY_VALUE(resolution) AS resolution
        FROM rep_periods_data GROUP BY milestone_year, rep_period
    ) SELECT w.scenario, v.id, {cost} {source} ORDER BY w.scenario, v.id"
    );
    let expr_name = match family {
        OtherOperationalCost::VintageFlow => "vintage_flows_operational_cost_per_scenario",
        OtherOperationalCost::UnitsOn => "units_on_operational_cost_per_scenario",
        OtherOperationalCost::StartUp => "start_up_operational_cost_per_scenario",
        OtherOperationalCost::ShutDown => "shut_down_operational_cost_per_scenario",
    };
    let (mut scenarios, positions) = scenario_costs(connection, expr_name)?;
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let scenario: i32 = row.get(0)?;
        let variable = variable_id(variables, table, row.get(1)?)?;
        let coefficient: f64 = row.get(2)?;
        if !coefficient.is_finite() {
            return Err(OperationalCostError::NonFiniteCoefficient);
        }
        scenarios[positions[&scenario]]
            .terms
            .push((variable, coefficient));
    }
    Ok(scenarios)
}
