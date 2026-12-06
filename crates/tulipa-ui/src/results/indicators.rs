//! Primary and final energy indicators of IESA models per milestone year.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use super::{clean_unit, network::identity, text, Run};
use crate::input_review::scan;
use crate::util::ApiResult;

const END_USE_SECTORS: [&str; 5] = ["Agriculture", "Residential", "Services", "Industry", "Transport"];

/// Metadata file for one year: the combined file, else `<stem>-<year>`.
fn year_metadata(run: &Run, stem: &str, year: i64) -> Option<String> {
    let root = run.dataset.as_deref()?;
    let combined = format!("metadata/{stem}");
    if root.join(format!("{combined}.csv")).is_file() {
        return scan(root, &combined, false);
    }
    root.join(format!("{combined}-{year}.csv"))
        .is_file()
        .then(|| scan(root, &format!("{combined}-{year}"), false))
        .flatten()
}

fn lookup(run: &Run, sql: &str, value: impl Fn(&Value) -> String) -> ApiResult<HashMap<String, String>> {
    Ok(run.rows(sql, &[])?.iter().map(|row| (text(&row["asset"]), value(&row["value"]))).collect())
}

pub(super) fn energy_indicators(run: &Run) -> ApiResult {
    let empty = || Ok(json!({"rows": [], "definitions": {}}));
    if !run.iesa || run.dataset.is_none() {
        return empty();
    }
    let annual = run.rows(
        "SELECT flow.from_asset, flow.to_asset, flow.milestone_year, flow.value, coalesce(topology.carrier, '') AS carrier
         FROM ui_annual_flow AS flow LEFT JOIN ui_topology AS topology USING (from_asset, to_asset)
         ORDER BY flow.milestone_year",
        &[],
    )?;
    let types = lookup(run, "SELECT asset, type AS value FROM ui_asset", text)?;
    let mut years: Vec<i64> = annual.iter().filter_map(|row| row["milestone_year"].as_i64()).collect();
    years.dedup();
    let mut output = Vec::new();
    for year in years {
        let (Some(technologies), Some(activities)) =
            (year_metadata(run, "technology-assets", year), year_metadata(run, "activity-assets", year))
        else {
            continue;
        };
        let sectors = lookup(run, &format!("SELECT asset, any_value(sector) AS value FROM {technologies} GROUP BY asset"), text)?;
        let units = lookup(run, &format!("SELECT asset, any_value(units) AS value FROM {activities} GROUP BY asset"), clean_unit)?;
        let sector = |asset: &str| sectors.get(asset).map_or("", String::as_str);
        let in_pj = |asset: &str| units.get(asset).is_some_and(|unit| unit == "PJ");
        let rows: Vec<(String, String, f64, String)> = annual
            .iter()
            .filter(|row| row["milestone_year"].as_i64() == Some(year))
            .map(|row| {
                let value = row["value"].as_f64().unwrap_or(0.0);
                (text(&row["from_asset"]), text(&row["to_asset"]), value, text(&row["carrier"]))
            })
            .collect();
        let same_sector_outputs: HashSet<(&str, &str)> = rows
            .iter()
            .filter(|(from, to, ..)| END_USE_SECTORS.contains(&sector(from)) && in_pj(to))
            .map(|(from, to, ..)| (to.as_str(), sector(from)))
            .collect();
        let (mut primary, mut fin, mut electricity, mut imports) = (0.0, 0.0, 0.0, 0.0);
        for (from, to, value, carrier) in &rows {
            if types.get(from).is_some_and(|kind| kind == "producer") && in_pj(to) && sector(from) != "Power EU" {
                primary += value;
            }
            if let Some((source, target, "Electricity")) = identity(from) {
                if source == "EU" {
                    imports += value;
                }
                if target == "EU" {
                    imports -= value;
                }
            }
            let end_use = sector(to);
            let electric = carrier == "Electricity";
            if END_USE_SECTORS.contains(&end_use)
                && in_pj(from)
                && (electric || !same_sector_outputs.contains(&(from.as_str(), end_use)))
            {
                fin += value;
                if electric {
                    electricity += value;
                }
            }
        }
        output.push(json!({
            "year": year,
            "primaryEnergy": primary + imports,
            "finalEnergy": fin,
            "electricFinalEnergy": electricity,
            "electrificationRate": if fin > 0.0 { 100.0 * electricity / fin } else { 0.0 },
            "netElectricityImports": imports,
        }));
    }
    if output.is_empty() {
        return empty();
    }
    Ok(json!({
        "rows": output,
        "definitions": {
            "primaryEnergy": "Annual PJ output from producer assets into PJ activity hubs, excluding EU internal generation and adding net EU electricity imports (direct-equivalent supply boundary).",
            "finalEnergy": "Annual PJ crossing into Agriculture, Residential, Services, Industry, or Transport; non-electric carriers produced within the same end-use sector are excluded to avoid internal conversion double counting.",
            "electrificationRate": "Electricity within the final-energy boundary divided by total final energy.",
        },
    }))
}
