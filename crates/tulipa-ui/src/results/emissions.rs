//! CO2 balance of IESA models: emissions to air, air removal, capture,
//! utilization and storage, from the emission activities in the metadata.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Value};

use super::{clean_unit, sql_list, text, Run};
use crate::api::Request;
use crate::util::ApiResult;

fn unavailable() -> ApiResult {
    Ok(json!({"available": false, "rows": [], "totals": {}}))
}

fn assets(run: &Run, sql: &str) -> ApiResult<HashSet<String>> {
    Ok(run.column(sql, &[])?.iter().map(text).collect())
}

pub(super) fn emissions(run: &Run, request: &Request) -> ApiResult {
    if run.catalog.technology_source.is_none() || run.catalog.activity_source.is_none() {
        return unavailable();
    }
    let group_by = request.param("groupBy").unwrap_or("sector");
    let (technologies, activities) = (&run.catalog.technologies, &run.catalog.activities);
    let emitted = run.rows(
        &format!("SELECT asset, units FROM {activities} WHERE emission_target_bin <> 0 ORDER BY asset"),
        &[],
    )?;
    let emitted_set: HashSet<String> = emitted.iter().map(|row| text(&row["asset"])).collect();
    let storage = assets(run, &format!("SELECT asset FROM {technologies} WHERE lower(name) LIKE '%co2 storage%'"))?;
    let hubs = assets(run, &format!("SELECT asset FROM {activities} WHERE lower(name) LIKE '%co2%ccus%network%'"))?;
    let list = |set: &HashSet<String>| sql_list(set.iter().map(String::as_str));
    // Technologies both fed by and feeding the CCUS network only move CO2 around.
    let transfer = if hubs.is_empty() {
        HashSet::new()
    } else {
        let hub_list = list(&hubs);
        assets(
            run,
            &format!(
                "SELECT CASE WHEN from_asset IN ({hub_list}) THEN to_asset ELSE from_asset END AS asset
                 FROM ui_topology WHERE from_asset IN ({hub_list}) OR to_asset IN ({hub_list})
                 GROUP BY 1 HAVING bool_or(from_asset IN ({hub_list})) AND bool_or(to_asset IN ({hub_list}))"
            ),
        )?
    };
    let either: HashSet<String> = emitted_set.union(&hubs).cloned().collect();
    if either.is_empty() && storage.is_empty() {
        return unavailable();
    }
    let flows = run.rows(
        &format!(
            "SELECT from_asset, to_asset, milestone_year, value FROM ui_annual_flow
             WHERE from_asset IN ({either}) OR to_asset IN ({either}) OR to_asset IN ({storage})",
            either = if either.is_empty() { "NULL".to_owned() } else { list(&either) },
            storage = if storage.is_empty() { "NULL".to_owned() } else { list(&storage) },
        ),
        &[],
    )?;
    let metadata: HashMap<String, Value> = run
        .rows(&format!("SELECT asset, sector, subsector, node FROM {technologies}"), &[])?
        .into_iter()
        .map(|row| (text(&row["asset"]), row))
        .collect();

    let mut grouped: BTreeMap<(i64, String, &str), f64> = BTreeMap::new();
    let mut totals: BTreeMap<(i64, &str), f64> = BTreeMap::new();
    for row in &flows {
        let (from, to) = (text(&row["from_asset"]), text(&row["to_asset"]));
        let (year, value) = (row["milestone_year"].as_i64().unwrap_or(0), row["value"].as_f64().unwrap_or(0.0));
        let mut add = |total| *totals.entry((year, total)).or_default() += value;
        let category = if emitted_set.contains(&to) {
            add("toAir");
            "To air"
        } else if emitted_set.contains(&from) {
            add("airRemoval");
            "Air removal"
        } else if storage.contains(&to) {
            add("stored");
            "Stored"
        } else {
            "CCUS network"
        };
        if hubs.contains(&to) && !hubs.contains(&from) && !transfer.contains(&from) && !storage.contains(&from) {
            add("captured");
        }
        if hubs.contains(&from) && !transfer.contains(&to) && !storage.contains(&to) {
            add("utilized");
        }
        if category == "CCUS network" {
            continue;
        }
        let counterparty = if category == "Air removal" { &to } else { &from };
        let meta = metadata.get(counterparty).or_else(|| metadata.get(&to));
        let field = |name: &str, default: &str| {
            meta.map(|meta| text(&meta[name])).filter(|value| !value.is_empty()).unwrap_or_else(|| default.to_owned())
        };
        let group = match group_by {
            "node" => field("node", "NL"),
            "subsector" => field("subsector", "Other"),
            _ => field("sector", "Other"),
        };
        *grouped.entry((year, group, category)).or_default() += value;
    }
    let rows: Vec<Value> = grouped
        .into_iter()
        .map(|((period, group, category), value)| json!({"period": period, "group": group, "category": category, "value": value}))
        .collect();
    let years: Vec<i64> = totals.keys().map(|(year, _)| *year).collect();
    let summary_year = match request.int("year")? {
        Some(year) if years.contains(&year) => year,
        _ => years.iter().copied().max().unwrap_or(0),
    };
    let total = |name| totals.get(&(summary_year, name)).copied().unwrap_or(0.0);
    let target = match run.scan("annual-activity-balances") {
        Some(source) if !emitted_set.is_empty() => run
            .rows(
                &format!(
                    "SELECT balance_sense, annual_rhs FROM {source}
                     WHERE asset IN ({}) AND milestone_year = {summary_year} LIMIT 1",
                    list(&emitted_set)
                ),
                &[],
            )?
            .first()
            .map(|row| json!({"sense": row["balance_sense"], "value": row["annual_rhs"]})),
        _ => None,
    };
    let unit = emitted.first().map_or_else(|| "units".to_owned(), |row| clean_unit(&row["units"]));
    Ok(json!({
        "available": true,
        "rows": rows,
        "totals": {
            "toAir": total("toAir"), "airRemoval": total("airRemoval"), "netToAir": total("toAir") - total("airRemoval"),
            "captured": total("captured"), "utilized": total("utilized"), "stored": total("stored"),
        },
        "target": target,
        "summaryYear": summary_year,
        "groupBy": group_by,
        "unit": format!("{unit}/year"),
    }))
}
