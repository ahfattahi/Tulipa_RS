use duckdb::Connection;

use crate::matrix::{ModelBuilder, Variable, VariableId, VariableType};
use crate::variables::create::{add_variables, VariableError};

#[derive(Debug)]
pub struct DecommissionVariables {
    pub assets: Vec<VariableId>,
    pub flows: Vec<VariableId>,
    pub assets_energy: Vec<VariableId>,
}

fn read_decommission_variables(
    connection: &Connection,
    table: &str,
    flow: bool,
    energy: bool,
) -> Result<Vec<Variable>, VariableError> {
    // Upstream only reads attribute columns per row, so an empty table may omit them.
    let count: i64 = connection.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let keys = if flow {
        "from_asset, to_asset"
    } else {
        "asset, NULL AS to_asset"
    };
    let integer = if energy {
        "investment_integer_storage_energy"
    } else {
        "investment_integer"
    };
    let mut statement = connection.prepare(&format!(
        "SELECT id, {keys}, milestone_year, commission_year, {integer} FROM {table} ORDER BY id"
    ))?;
    let mut rows = statement.query([])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(result.len() + 1) {
            return Err(VariableError::InvalidIndex {
                table: table.to_owned(),
                id,
            });
        }
        let asset: String = row.get(1)?;
        let to = if flow {
            Some(row.get::<_, String>(2)?)
        } else {
            None
        };
        let year: i32 = row.get(3)?;
        let commission: i32 = row.get(4)?;
        let integer: bool = row.get(5)?;
        let name = match to {
            Some(to) => format!("flows_decommission[({asset:?}, {to:?}),{year},{commission}]"),
            None if energy => format!("assets_decommission_energy[{asset},{year},{commission}]"),
            None => format!("assets_decommission[{asset},{year},{commission}]"),
        };
        result.push(Variable {
            name,
            lower: 0.0,
            upper: f64::INFINITY,
            objective: 0.0,
            kind: if integer {
                VariableType::Integer
            } else {
                VariableType::Continuous
            },
        });
    }
    Ok(result)
}

pub fn add_decommission_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<DecommissionVariables, VariableError> {
    let assets = read_decommission_variables(connection, "var_assets_decommission", false, false)?;
    let flows = read_decommission_variables(connection, "var_flows_decommission", true, false)?;
    let energy =
        read_decommission_variables(connection, "var_assets_decommission_energy", false, true)?;
    Ok(DecommissionVariables {
        assets: add_variables(model, assets)?,
        flows: add_variables(model, flows)?,
        assets_energy: add_variables(model, energy)?,
    })
}
