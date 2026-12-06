//! Transport corridors and per-node metrics for the network map.
//!
//! IESA models encode corridors in technology names (`tech__CL1_Elc_CL2`) and
//! are drawn on the Dutch cluster geography. Generic models draw their
//! transport flows between schematic node positions.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;

use serde_json::{json, Value};

use super::{text, year_filter, Run};
use crate::api::Request;
use crate::util::ApiResult;

/// `CL07` -> `CL7` for `prefix = "CL"`.
fn numbered(value: &str, prefix: &str) -> Option<String> {
    let digits = value.strip_prefix(prefix)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(format!("{prefix}{}", digits.parse::<u32>().ok()?))
}

/// `(source, target, commodity)` of an IESA transport technology.
pub(super) fn identity(asset: &str) -> Option<(String, String, &'static str)> {
    let electricity = |source: String, target: String| Some((source, target, "Electricity"));
    match asset {
        "tech__PNL04_01" => return electricity("EU".into(), "NL".into()),
        "tech__PEU01_03" => return electricity("NL".into(), "EU".into()),
        _ => {}
    }
    let parts: Vec<&str> = asset.strip_prefix("tech__")?.split('_').collect();
    match parts[..] {
        [node, "PNL04", "01"] => electricity("EU".into(), numbered(node, "CL")?),
        [node, "PEU01", "03"] => electricity(numbered(node, "CL")?, "EU".into()),
        [node, "PNL04", hub] => electricity(
            numbered(hub, "NS")?,
            numbered(node, "CL").or_else(|| numbered(node, "NS"))?,
        ),
        [to, carrier, from] => {
            let commodity = match carrier {
                "Elc" => "Electricity",
                "Gas" => "Natural gas",
                "Hyd" => "Hydrogen",
                "Ccs" => "CO2",
                _ => return None,
            };
            Some((numbered(from, "CL")?, numbered(to, "CL")?, commodity))
        }
        _ => None,
    }
}

fn iesa_unit(commodity: &str) -> &'static str {
    if commodity == "CO2" {
        "Mton/year"
    } else {
        "PJ/year"
    }
}

/// Commodity name used by the map's carrier selector.
fn commodity(carrier: &str) -> String {
    let lower = carrier.to_lowercase();
    let known: [(&[&str], &str); 4] = [
        (&["electric", "power"], "Electricity"),
        (&["gas", "methane"], "Natural gas"),
        (&["hydrogen", "h2"], "Hydrogen"),
        (&["co2", "carbon", "emission"], "CO2"),
    ];
    match known.iter().find(|(patterns, _)| patterns.iter().any(|pattern| lower.contains(pattern))) {
        Some((_, name)) => (*name).to_owned(),
        None if carrier.is_empty() => "Electricity".to_owned(),
        None => carrier.to_owned(),
    }
}

const EXTERNAL_NODES: [(&str, &str, &str, f64, f64); 6] = [
    ("EU", "EU / neighbouring countries", "External market", 7.25, 51.05),
    ("NS1", "North Sea hub 1", "Offshore hub", 3.45, 55.05),
    ("NS2", "North Sea hub 2", "Offshore hub", 3.30, 54.40),
    ("NS3", "North Sea hub 3", "Offshore hub", 3.50, 53.75),
    ("NS4", "North Sea hub 4", "Offshore hub", 3.75, 53.10),
    ("NS5", "North Sea hub 5", "Offshore hub", 4.05, 52.45),
];

fn node(id: &str, name: &str, kind: &str, longitude: f64, latitude: f64, always_visible: bool) -> Value {
    let mut node = json!({"id": id, "name": name, "type": kind, "longitude": longitude, "latitude": latitude});
    if always_visible {
        node["alwaysVisible"] = json!(true);
    }
    node
}

/// Generic model nodes on a ring around the map centre.
fn ring(ids: &BTreeSet<String>) -> Vec<Value> {
    let count = ids.len().max(1) as f64;
    ids.iter()
        .enumerate()
        .map(|(index, id)| {
            let angle = TAU * index as f64 / count;
            node(id, id, "Model node (schematic position)", 5.3 + 1.6 * angle.sin(), 52.15 + angle.cos(), true)
        })
        .collect()
}

/// Metric rows summed into one national node per (category, unit).
fn national(rows: Vec<Value>, field: &str) -> Vec<Value> {
    let mut totals: BTreeMap<(String, String), Value> = BTreeMap::new();
    for row in rows {
        let category = row.get("category").map_or_else(|| "Demand".to_owned(), text);
        let value = row[field].as_f64().unwrap_or(0.0);
        let total = totals.entry((category, text(&row["unit"]))).or_insert_with(|| {
            let mut total = row.clone();
            total["id"] = json!("NL");
            total[field] = json!(0.0);
            total
        });
        total[field] = json!(total[field].as_f64().unwrap_or(0.0) + value);
    }
    totals.into_values().collect()
}

type Corridor = (String, String, String);

fn ordered(source: &str, target: &str, commodity: &str) -> Corridor {
    let (first, second) = if source <= target { (source, target) } else { (target, source) };
    (first.to_owned(), second.to_owned(), commodity.to_owned())
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

/// Directed annual flow and capacity per corridor.
fn corridors(
    run: &Run,
    year: Option<i64>,
    wanted: impl Fn(&str) -> bool,
) -> ApiResult<(BTreeMap<Corridor, f64>, BTreeMap<Corridor, f64>)> {
    let mut directed: BTreeMap<Corridor, f64> = BTreeMap::new();
    let mut capacity: BTreeMap<Corridor, f64> = BTreeMap::new();
    // Both directions of a corridor carry the same capacity: keep the largest.
    let mut add_capacity = |key: Corridor, value: f64| {
        let entry = capacity.entry(key).or_default();
        *entry = entry.max(value);
    };
    if run.iesa {
        let flows = run.rows(
            &format!(
                "SELECT from_asset AS asset, sum(value) AS value FROM ui_annual_flow
                 WHERE starts_with(from_asset, 'tech__'){} GROUP BY 1",
                year_filter(year, "milestone_year")
            ),
            &[],
        )?;
        for row in flows {
            let Some((source, target, commodity)) = identity(&text(&row["asset"])) else { continue };
            if wanted(commodity) {
                *directed.entry((source, target, commodity.to_owned())).or_default() += number(&row["value"]);
            }
        }
        let units = run.rows(
            &format!(
                "SELECT asset, sum(units) AS capacity FROM ui_units WHERE true{} GROUP BY asset",
                year_filter(year, "milestone_year")
            ),
            &[],
        )?;
        for row in units {
            if let Some((source, target, commodity)) = identity(&text(&row["asset"])) {
                add_capacity(ordered(&source, &target, commodity), number(&row["capacity"]));
            }
        }
    } else {
        let flows = run.rows(
            &format!(
                "SELECT topology.from_asset, topology.to_asset, coalesce(topology.carrier, '') AS carrier,
                        coalesce(sum(flow.forward), 0) AS forward, coalesce(sum(flow.reverse), 0) AS reverse
                 FROM ui_topology AS topology
                 LEFT JOIN ui_annual_flow AS flow
                   ON flow.from_asset = topology.from_asset AND flow.to_asset = topology.to_asset{}
                 WHERE topology.is_transport GROUP BY ALL",
                year_filter(year, "flow.milestone_year")
            ),
            &[],
        )?;
        for row in flows {
            let (from, to) = (text(&row["from_asset"]), text(&row["to_asset"]));
            let commodity = commodity(&text(&row["carrier"]));
            if wanted(&commodity) {
                *directed.entry((from.clone(), to.clone(), commodity.clone())).or_default() += number(&row["forward"]);
                *directed.entry((to, from, commodity)).or_default() += number(&row["reverse"]);
            }
        }
        let units = run.rows(
            &format!(
                "SELECT from_asset, to_asset, coalesce(any_value(topology.carrier), '') AS carrier,
                        any_value(topology.capacity) * sum(units.units) AS capacity
                 FROM ui_topology AS topology JOIN ui_flow_units AS units USING (from_asset, to_asset)
                 WHERE topology.is_transport{} GROUP BY from_asset, to_asset",
                year_filter(year, "units.milestone_year")
            ),
            &[],
        )?;
        for row in units {
            let commodity = commodity(&text(&row["carrier"]));
            add_capacity(
                ordered(&text(&row["from_asset"]), &text(&row["to_asset"]), &commodity),
                number(&row["capacity"]),
            );
        }
    }
    Ok((directed, capacity))
}

/// VRES generation, installed capacity and potential per node and category.
fn vres_metrics(run: &Run, year: Option<i64>) -> ApiResult<[Vec<Value>; 3]> {
    if !run.iesa || run.catalog.technology_source.is_none() {
        return Ok(Default::default());
    }
    let vres = format!(
        "WITH vres AS (
             SELECT asset,
                    coalesce(node, nullif(regexp_extract(main_activity, 'Electricity (NS[0-9]+)', 1), ''),
                             nullif(regexp_extract(sector, 'Power (NS[0-9]+)', 1), ''), 'NL') AS id,
                    CASE WHEN contains(lower(profile_type), 'offshore') OR contains(main_activity, ' NS')
                           OR contains(sector, ' NS') THEN 'Wind Offshore'
                         WHEN contains(lower(profile_type), 'wind') THEN 'Wind Onshore'
                         ELSE 'Solar' END AS category,
                    replace(replace(units, '[', ''), ']', '') AS unit
             FROM {}
             WHERE starts_with(sector, 'Power')
               AND (contains(lower(profile_type), 'wind') OR contains(lower(profile_type), 'sun'))
         )",
        run.catalog.technologies
    );
    let query = |select: &str, from: &str, filter: &str, column: &str| {
        run.rows(
            &format!(
                "{vres} SELECT vres.id, vres.category, {select} FROM {from} JOIN vres USING (asset)
                 WHERE true{} GROUP BY vres.id, vres.category HAVING {column} > 1e-9 ORDER BY 1, 2",
                year_filter(year, filter)
            ),
            &[],
        )
    };
    Ok([
        query(
            "sum(flow.value) AS generation, 'PJ/year' AS unit",
            "(SELECT flow.from_asset AS asset, flow.milestone_year, flow.value FROM ui_annual_flow AS flow
              JOIN ui_topology AS topology USING (from_asset, to_asset) WHERE topology.carrier = 'Electricity') AS flow",
            "flow.milestone_year",
            "generation",
        )?,
        query(
            "sum(units.units) AS capacity, any_value(vres.unit) AS unit",
            "ui_units AS units",
            "units.milestone_year",
            "capacity",
        )?,
        query(
            "sum(coalesce(commission.investment_limit, commission.investment_max_limit)) AS potential,
             any_value(vres.unit) AS unit",
            "ui_commission AS commission",
            "commission.commission_year",
            "potential",
        )?,
    ])
}

fn node_demand(run: &Run, year: Option<i64>) -> ApiResult<Vec<Value>> {
    if run.iesa {
        return run.rows(
            &format!(
                "SELECT coalesce(nullif(regexp_extract(from_asset, '^act__(CL[0-9]+)_', 1), ''), 'NL') AS id,
                        sum(value) AS demand, 'PJ/year' AS unit
                 FROM ui_annual_flow
                 WHERE starts_with(from_asset, 'act__') AND starts_with(to_asset, 'tech__')
                   AND contains(lower(from_asset), 'electricity') AND ends_with(from_asset, '_Post')
                   AND regexp_extract(from_asset, '^act__(CL[0-9]+)_', 1) = regexp_extract(to_asset, '^tech__(CL[0-9]+)_', 1){}
                 GROUP BY id ORDER BY demand DESC",
                year_filter(year, "milestone_year")
            ),
            &[],
        );
    }
    run.rows(
        &format!(
            "SELECT flow.to_asset AS id, sum(flow.value) AS demand, 'MWh/year' AS unit
             FROM ui_annual_flow AS flow
             JOIN ui_asset AS asset ON asset.asset = flow.to_asset
             LEFT JOIN ui_topology AS topology USING (from_asset, to_asset)
             WHERE asset.type = 'consumer'
               AND regexp_matches(lower(coalesce(topology.carrier, 'electricity')), 'electric|power'){}
             GROUP BY 1 HAVING demand > 1e-9 ORDER BY demand DESC",
            year_filter(year, "flow.milestone_year")
        ),
        &[],
    )
}

pub(super) fn network(run: &Run, request: &Request) -> ApiResult {
    let selected = request.param("commodity").unwrap_or("All");
    let year = request.int("year")?;
    let regional = !run
        .rows(
            "SELECT 1 FROM ui_flow WHERE regexp_matches(from_asset, '^(tech|act)__CL[0-9]+_')
                OR regexp_matches(to_asset, '^(tech|act)__CL[0-9]+_') LIMIT 1",
            &[],
        )?
        .is_empty();
    let (directed, capacity) = corridors(run, year, |commodity| selected == "All" || commodity == selected)?;

    let pairs: BTreeSet<Corridor> = directed
        .keys()
        .map(|(source, target, commodity)| ordered(source, target, commodity))
        .collect();
    let mut links: Vec<Value> = Vec::new();
    for key in pairs {
        let (first, second, commodity) = &key;
        let flow = |from: &str, to: &str| {
            directed
                .get(&(from.to_owned(), to.to_owned(), commodity.clone()))
                .copied()
                .unwrap_or(0.0)
        };
        let (forward, reverse) = (flow(first, second), flow(second, first));
        let net = forward - reverse;
        let national_link = !regional && first == "EU" && second == "NL";
        if run.iesa && net.abs() <= 1e-9 && !national_link {
            continue;
        }
        let (source, target, source_to_target, target_to_source) = if net >= 0.0 {
            (first, second, forward, reverse)
        } else {
            (second, first, reverse, forward)
        };
        let (unit, capacity_unit) = if run.iesa {
            (iesa_unit(commodity), iesa_unit(commodity))
        } else {
            ("MWh/year", "MW")
        };
        links.push(json!({
            "source": source, "target": target, "commodity": commodity,
            "value": net.abs(), "forward": forward, "reverse": reverse,
            "sourceToTarget": source_to_target, "targetToSource": target_to_source,
            "unit": unit, "capacity": capacity.get(&key).copied().unwrap_or(0.0), "capacityUnit": capacity_unit,
        }));
    }
    links.sort_by(|left, right| number(&right["value"]).total_cmp(&number(&left["value"])));

    let mut demand = node_demand(run, year)?;
    let [mut generation, mut installed, mut potential] = vres_metrics(run, year)?;
    let external_nodes: Vec<Value> = if regional {
        EXTERNAL_NODES
            .iter()
            .map(|(id, name, kind, longitude, latitude)| node(id, name, kind, *longitude, *latitude, false))
            .collect()
    } else if !run.iesa && !links.is_empty() {
        let ids = links
            .iter()
            .flat_map(|link| [text(&link["source"]), text(&link["target"])])
            .chain(demand.iter().map(|row| text(&row["id"])))
            .collect();
        ring(&ids)
    } else {
        demand = national(demand, "demand");
        generation = national(generation, "generation");
        installed = national(installed, "capacity");
        potential = national(potential, "potential");
        if links.is_empty() {
            let commodity = if selected == "All" { "Electricity" } else { selected };
            let unit = if run.iesa { iesa_unit(commodity) } else { "MWh/year" };
            links.push(json!({
                "source": "NL", "target": "EU", "commodity": commodity, "value": 0.0,
                "sourceToTarget": 0.0, "targetToSource": 0.0, "unit": unit, "capacity": 0.0, "placeholder": true,
            }));
        }
        let (name, kind) = if run.iesa {
            ("Netherlands", "National node")
        } else {
            ("Model", "Model (single node)")
        };
        let (id, eu_name, eu_kind, longitude, latitude) = EXTERNAL_NODES[0];
        vec![
            node("NL", name, kind, 5.3, 52.15, true),
            node(id, eu_name, eu_kind, longitude, latitude, true),
        ]
    };
    Ok(json!({
        "available": !links.is_empty(),
        "regional": regional,
        "links": links,
        "externalNodes": external_nodes,
        "nodeDemand": demand,
        "nodeVres": generation,
        "nodeVresCapacity": installed,
        "nodeVresPotential": potential,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_iesa_corridors() {
        let corridor = |source: &str, target: &str, commodity| Some((source.to_owned(), target.to_owned(), commodity));
        assert_eq!(identity("tech__PNL04_01"), corridor("EU", "NL", "Electricity"));
        assert_eq!(identity("tech__CL02_Hyd_CL10"), corridor("CL10", "CL2", "Hydrogen"));
        assert_eq!(identity("tech__CL3_PNL04_NS02"), corridor("NS2", "CL3", "Electricity"));
        assert_eq!(identity("tech__CL4_PNL04_01"), corridor("EU", "CL4", "Electricity"));
        assert_eq!(identity("tech__CL4_PEU01_03"), corridor("CL4", "EU", "Electricity"));
        assert_eq!(identity("tech__CL1_Elc_NL"), None);
        assert_eq!(identity("act__CL1_Elc_CL2"), None);
        assert_eq!(commodity("methane"), "Natural gas");
        assert_eq!(commodity("heat"), "heat");
    }
}
