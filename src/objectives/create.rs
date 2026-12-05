use std::fmt;

use duckdb::Connection;

use crate::expressions::multi_year::AffineExpression;
use crate::expressions::operational_costs::ScenarioCost;
use crate::matrix::{ModelBuilder, ModelError, VariableId};
use crate::model_preparation::ModelParameters;

#[derive(Debug)]
pub enum ObjectiveError {
    Database(duckdb::Error),
    Model(ModelError),
    InvalidIndex(i64),
    InvalidRiskParameters,
    CountMismatch { expected: usize, actual: usize },
}

impl fmt::Display for ObjectiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InvalidIndex(id) => {
                write!(f, "objective variable indices are not contiguous at {id}")
            }
            Self::InvalidRiskParameters => write!(f, "CVaR alpha must be finite and in [0, 1)"),
            Self::CountMismatch { expected, actual } => {
                write!(f, "objective costs have {actual} rows, expected {expected}")
            }
        }
    }
}

impl std::error::Error for ObjectiveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}

impl From<duckdb::Error> for ObjectiveError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ModelError> for ObjectiveError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub(crate) fn add_expected_operational_cost(
    model: &mut ModelBuilder,
    scenarios: &[ScenarioCost],
    lambda: f64,
) -> Result<(), ModelError> {
    if !lambda.is_finite() {
        return Err(ModelError::NonFiniteCoefficient);
    }
    for scenario in scenarios {
        for &(variable, cost) in &scenario.terms {
            model.add_objective_coefficient(
                variable,
                (1.0 - lambda) * scenario.probability * cost,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn add_costs(
    connection: &Connection,
    model: &mut ModelBuilder,
    variables: &[VariableId],
    query: &str,
) -> Result<(), ObjectiveError> {
    let mut statement = connection.prepare(query)?;
    let mut rows = statement.query([])?;
    let mut costs = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(costs.len() + 1) {
            return Err(ObjectiveError::InvalidIndex(id));
        }
        let cost: f64 = row.get(1)?;
        if !cost.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        costs.push(cost);
    }
    if costs.len() != variables.len() {
        return Err(ObjectiveError::CountMismatch {
            expected: variables.len(),
            actual: costs.len(),
        });
    }
    for (&variable, cost) in variables.iter().zip(costs) {
        model.add_objective_coefficient(variable, cost)?;
    }
    Ok(())
}

pub(crate) fn add_expression_costs(
    connection: &Connection,
    model: &mut ModelBuilder,
    expressions: &[&[AffineExpression]],
    query: &str,
) -> Result<(), ObjectiveError> {
    let mut statement = connection.prepare(query)?;
    let mut rows = statement.query([])?;
    let mut costs = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(costs.len() + 1) {
            return Err(ObjectiveError::InvalidIndex(id));
        }
        let cost: f64 = row.get(1)?;
        if !cost.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        costs.push(cost);
    }
    for expression_set in expressions {
        if expression_set.len() != costs.len() {
            return Err(ObjectiveError::CountMismatch {
                expected: expression_set.len(),
                actual: costs.len(),
            });
        }
    }
    let mut constant = 0.0;
    let mut terms = Vec::new();
    for expression_set in expressions {
        for (expression, &cost) in expression_set.iter().zip(&costs) {
            constant += cost * expression.constant;
            terms.extend(
                expression
                    .terms
                    .iter()
                    .map(|&(variable, coefficient)| (variable, coefficient * cost)),
            );
        }
    }
    model.add_objective_terms(constant, &terms)?;
    Ok(())
}

#[derive(Debug)]
pub enum ObjectivePreparationError {
    Database(duckdb::Error),
    MissingOrInvalidDiscountParameters,
}

impl fmt::Display for ObjectivePreparationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::MissingOrInvalidDiscountParameters => write!(
                f,
                "discount rate and discount year must be present, and rate must be finite"
            ),
        }
    }
}

impl std::error::Error for ObjectivePreparationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::MissingOrInvalidDiscountParameters => None,
        }
    }
}

impl From<duckdb::Error> for ObjectivePreparationError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

fn investment_discount_sql(
    cost: &str,
    rate: &str,
    lifetime: &str,
    year: &str,
    suffix: &str,
    weight: &str,
    end: i32,
) -> String {
    let annualized = format!("annualized_cost{suffix}");
    let salvage = format!("salvage_value{suffix}");
    format!(
        "CASE WHEN {rate} = 0 THEN {cost} / {lifetime}
              ELSE {rate} / (1 - 1 / ((1 + {rate}) ** {lifetime})) * {cost}
         END AS {annualized},
         CASE WHEN {year} + {lifetime} <= {end} + 1 THEN 0.0
              WHEN {rate} = 0 THEN {annualized} * ({year} + {lifetime} - {end} - 1)
              ELSE -{annualized} * ((1 / (1 + {rate})) ^ ({year} + {lifetime} - {end} - 1) - 1) / {rate}
         END AS {salvage},
         CASE WHEN {cost} = 0 THEN 0.0
              ELSE investment_year_discount * (1 + {rate} - {salvage} / {cost})
         END AS {weight}"
    )
}

fn discount_in_between_sql(keys: &[&str], source: &str, rate: f64, discount_year: i32) -> String {
    let keys_csv = keys.join(", ");
    let qualified = keys
        .iter()
        .map(|key| format!("m.{key}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "WITH milestones AS (
            SELECT {keys_csv}, milestone_year AS current_year,
                   COALESCE(LEAD(milestone_year) OVER (PARTITION BY {keys_csv} ORDER BY milestone_year),
                            milestone_year + 1) AS next_year FROM {source}
         ), years_in_between AS (
            SELECT {qualified}, m.current_year, years.year
            FROM milestones AS m, LATERAL generate_series(m.current_year, m.next_year - 1) AS years(year)
         ), discounts AS (
            SELECT {keys_csv}, current_year AS milestone_year,
                   SUM(1 / (1 + {rate}) ^ (year - {discount_year}))
                      AS discount_factor_from_current_milestone_year_to_next_milestone_year
            FROM years_in_between GROUP BY {keys_csv}, milestone_year
         ) SELECT * FROM discounts"
    )
}

pub fn prepare_objective_tables(
    connection: &Connection,
    parameters: &ModelParameters,
) -> Result<(), ObjectivePreparationError> {
    let rate = parameters
        .social_rate
        .filter(|value| value.is_finite())
        .ok_or(ObjectivePreparationError::MissingOrInvalidDiscountParameters)?;
    let discount_year = parameters
        .discount_year
        .ok_or(ObjectivePreparationError::MissingOrInvalidDiscountParameters)?;
    let asset_discounts =
        discount_in_between_sql(&["asset"], "asset_milestone", rate, discount_year);
    let flow_discounts = discount_in_between_sql(
        &["from_asset", "to_asset"],
        "flow_milestone",
        rate,
        discount_year,
    );
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TEMP TABLE t_discount_assets_in_between_milestone_years AS {asset_discounts};
         CREATE OR REPLACE TEMP TABLE t_discount_flows_in_between_milestone_years AS {flow_discounts};"
    ))?;
    let asset_investment = investment_discount_sql(
        "asset_commission.investment_cost",
        "asset.discount_rate",
        "asset.economic_lifetime",
        "asset_milestone.milestone_year",
        "",
        "weight_for_asset_investment_discount",
        parameters.end_of_horizon,
    );
    let energy_investment = investment_discount_sql(
        "asset_commission.investment_cost_storage_energy",
        "asset.discount_rate",
        "asset.economic_lifetime",
        "asset_milestone.milestone_year",
        "_storage_energy",
        "weight_for_asset_investment_energy_discount",
        parameters.end_of_horizon,
    );
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TEMP TABLE t_objective_assets AS
         SELECT asset_milestone.asset, asset_milestone.milestone_year,
                asset_commission.investment_cost, asset.capacity, asset_commission.investment_cost_storage_energy,
                asset.capacity_storage_energy, asset_milestone.units_on_cost, asset_milestone.start_up_cost,
                asset_milestone.shut_down_cost,
                1 / (1 + {rate}) ^ (asset_milestone.milestone_year - {discount_year}) AS investment_year_discount,
                {asset_investment}, {energy_investment},
                years.discount_factor_from_current_milestone_year_to_next_milestone_year AS weight_for_operation_discounts
         FROM asset_milestone
         LEFT JOIN asset_commission ON asset_milestone.asset = asset_commission.asset
            AND asset_milestone.milestone_year = asset_commission.commission_year
         LEFT JOIN t_discount_assets_in_between_milestone_years AS years ON asset_milestone.asset = years.asset
            AND asset_milestone.milestone_year = years.milestone_year
         LEFT JOIN asset ON asset.asset = asset_milestone.asset"
    ))?;
    let flow_investment = investment_discount_sql(
        "flow_commission.investment_cost",
        "flow.discount_rate",
        "flow.economic_lifetime",
        "flow_milestone.milestone_year",
        "",
        "weight_for_flow_investment_discount",
        parameters.end_of_horizon,
    );
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TEMP TABLE t_objective_flows AS
         SELECT flow_milestone.from_asset, flow_milestone.to_asset, flow_milestone.milestone_year,
                flow_commission.investment_cost, flow.capacity, flow_milestone.commodity_price,
                flow_commission.producer_efficiency, flow_milestone.operational_cost,
                (flow_milestone.commodity_price / flow_commission.producer_efficiency) AS fuel_cost,
                (fuel_cost + flow_milestone.operational_cost) AS total_variable_cost,
                1 / (1 + {rate}) ^ (flow_milestone.milestone_year - {discount_year}) AS investment_year_discount,
                {flow_investment},
                years.discount_factor_from_current_milestone_year_to_next_milestone_year AS weight_for_operation_discounts
         FROM flow_milestone
         LEFT JOIN flow_commission ON flow_milestone.from_asset = flow_commission.from_asset
            AND flow_milestone.to_asset = flow_commission.to_asset
            AND flow_milestone.milestone_year = flow_commission.commission_year
         LEFT JOIN t_discount_flows_in_between_milestone_years AS years ON flow_milestone.from_asset = years.from_asset
            AND flow_milestone.to_asset = years.to_asset AND flow_milestone.milestone_year = years.milestone_year
         LEFT JOIN flow ON flow.from_asset = flow_commission.from_asset AND flow.to_asset = flow_commission.to_asset;
         CREATE OR REPLACE TEMP TABLE t_objective_vintage_flows AS
         SELECT var.from_asset, var.to_asset, var.milestone_year, var.commission_year,
                flow_milestone.commodity_price, flow_commission.producer_efficiency, flow_milestone.operational_cost,
                (flow_milestone.commodity_price / flow_commission.producer_efficiency) AS fuel_cost,
                (fuel_cost + flow_milestone.operational_cost) AS total_variable_cost,
                1 / (1 + {rate}) ^ (flow_milestone.milestone_year - {discount_year}) AS investment_year_discount,
                {flow_investment},
                years.discount_factor_from_current_milestone_year_to_next_milestone_year AS weight_for_operation_discounts
         FROM var_vintage_flow AS var
         LEFT JOIN flow_milestone ON var.from_asset = flow_milestone.from_asset
            AND var.to_asset = flow_milestone.to_asset AND var.milestone_year = flow_milestone.milestone_year
         LEFT JOIN flow ON var.from_asset = flow.from_asset AND var.to_asset = flow.to_asset
         LEFT JOIN flow_commission ON var.from_asset = flow_commission.from_asset
            AND var.to_asset = flow_commission.to_asset AND var.commission_year = flow_commission.commission_year
         LEFT JOIN t_discount_flows_in_between_milestone_years AS years ON var.from_asset = years.from_asset
            AND var.to_asset = years.to_asset AND var.milestone_year = years.milestone_year
         LEFT JOIN asset ON asset.asset = flow_milestone.from_asset
         WHERE asset.vintage_method = 'compact_efficiencies';"
    ))?;
    Ok(())
}
