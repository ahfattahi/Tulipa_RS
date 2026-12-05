use duckdb::Connection;

use crate::matrix::{ModelBuilder, Variable, VariableId, VariableType};
use crate::variables::create::{add_variables, VariableError};

#[derive(Debug)]
pub struct RiskVariables {
    pub threshold: Vec<VariableId>,
    pub tail_excess: Vec<VariableId>,
}

fn read_risk_variables(
    connection: &Connection,
    table: &str,
    scenario: bool,
) -> Result<Vec<Variable>, VariableError> {
    let scenario_column = if scenario { "scenario" } else { "NULL" };
    let mut statement = connection.prepare(&format!(
        "SELECT id, {scenario_column} FROM {table} ORDER BY id"
    ))?;
    let mut rows = statement.query([])?;
    let mut variables = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(variables.len() + 1) {
            return Err(VariableError::InvalidIndex {
                table: table.to_owned(),
                id,
            });
        }
        let name = if scenario {
            let scenario: i32 = row.get(1)?;
            format!("tail_excess_slack_xi[{scenario}]")
        } else {
            "value_at_risk_threshold_mu".to_owned()
        };
        variables.push(Variable {
            name,
            lower: 0.0,
            upper: f64::INFINITY,
            objective: 0.0,
            kind: VariableType::Continuous,
        });
    }
    Ok(variables)
}

pub fn add_conditional_value_at_risk_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<RiskVariables, VariableError> {
    let threshold = read_risk_variables(connection, "var_value_at_risk_threshold_mu", false)?;
    let tail_excess = read_risk_variables(connection, "var_tail_excess_slack_xi", true)?;
    Ok(RiskVariables {
        threshold: add_variables(model, threshold)?,
        tail_excess: add_variables(model, tail_excess)?,
    })
}
