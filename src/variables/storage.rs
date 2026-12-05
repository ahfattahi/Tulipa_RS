use duckdb::Connection;

use crate::matrix::{ModelBuilder, Variable, VariableId, VariableType};
use crate::variables::create::{add_variables, read_time_block_variables, VariableError};

#[derive(Debug)]
pub struct StorageVariables {
    pub intra: Vec<VariableId>,
    pub inter: Vec<VariableId>,
    pub accumulated: Vec<VariableId>,
    pub max_increase: Vec<VariableId>,
    pub max_decrease: Vec<VariableId>,
    pub is_charging: Vec<VariableId>,
}

enum StorageKind {
    Inter,
    Extremum,
    Charging,
}

fn read_storage_variables(
    connection: &Connection,
    name: &str,
    kind: StorageKind,
) -> Result<Vec<Variable>, VariableError> {
    let table = format!("var_{name}");
    let fields = match kind {
        StorageKind::Inter => "scenario, period_block_start, period_block_end, NULL",
        StorageKind::Extremum => "rep_period, NULL, NULL, NULL",
        StorageKind::Charging => {
            "rep_period, time_block_start, time_block_end, use_binary_storage_method"
        }
    };
    let mut statement = connection.prepare(&format!(
        "SELECT id, asset, milestone_year, {fields} FROM {table} ORDER BY id"
    ))?;
    let mut rows = statement.query([])?;
    let mut variables = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(variables.len() + 1) {
            return Err(VariableError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let (suffix, upper, kind) = match kind {
            StorageKind::Extremum => (format!("{period}"), f64::INFINITY, VariableType::Continuous),
            StorageKind::Inter => {
                let start: i32 = row.get(4)?;
                let end: i32 = row.get(5)?;
                (
                    format!("{period},{start}:{end}"),
                    f64::INFINITY,
                    VariableType::Continuous,
                )
            }
            StorageKind::Charging => {
                let start: i32 = row.get(4)?;
                let end: i32 = row.get(5)?;
                let method: String = row.get(6)?;
                (
                    format!("{period},{start}:{end}"),
                    1.0,
                    if method == "binary" {
                        VariableType::Integer
                    } else {
                        VariableType::Continuous
                    },
                )
            }
        };
        variables.push(Variable {
            name: format!("{name}[{asset},{year},{suffix}]"),
            lower: 0.0,
            upper,
            objective: 0.0,
            kind,
        });
    }
    Ok(variables)
}

pub fn add_storage_variables(
    connection: &Connection,
    model: &mut ModelBuilder,
) -> Result<StorageVariables, VariableError> {
    let intra = read_time_block_variables(
        connection,
        "var_storage_level_intra_rep_period",
        "storage_level_intra_rep_period",
        false,
        0.0,
    )?;
    let inter =
        read_storage_variables(connection, "storage_level_inter_period", StorageKind::Inter)?;
    let accumulated = read_time_block_variables(
        connection,
        "var_accumulated_storage_level_intra_rep_period",
        "accumulated_storage_level_intra_rep_period",
        false,
        f64::NEG_INFINITY,
    )?;
    let max_increase = read_storage_variables(
        connection,
        "max_storage_level_increase_intra_rep_period",
        StorageKind::Extremum,
    )?;
    let max_decrease = read_storage_variables(
        connection,
        "max_storage_level_decrease_intra_rep_period",
        StorageKind::Extremum,
    )?;
    let is_charging = read_storage_variables(connection, "is_charging", StorageKind::Charging)?;
    Ok(StorageVariables {
        intra: add_variables(model, intra)?,
        inter: add_variables(model, inter)?,
        accumulated: add_variables(model, accumulated)?,
        max_increase: add_variables(model, max_increase)?,
        max_decrease: add_variables(model, max_decrease)?,
        is_charging: add_variables(model, is_charging)?,
    })
}
