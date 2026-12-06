//! Hourly flexibility views: total power load and the operation of individual
//! flexible technologies (IESA contracts or storage assets) with prices.

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Value};

use super::{clean_unit, source, sql_list, text, Run, BLOCK_COLUMNS};
use crate::api::Request;
use crate::util::{sql_string, table_columns, ApiResult};

const POWER_LOAD: &str = "__total_power_load__";
const STORAGE_FAMILY: &str = "Storage and batteries";
const CONTRACTS: [(&str, &str); 5] = [
    ("iesa-storage-windows", STORAGE_FAMILY),
    ("iesa-shifting-flows", "Demand shifting"),
    ("iesa-ev-flows", "EV / V2G"),
    ("iesa-shedding-flows", "Industrial shedding"),
    ("iesa-chp-flows", "CHP"),
];

type Hourly = BTreeMap<i64, f64>;

/// Hour-of-year window of one milestone year.
///
/// Representative periods are mapped back onto the year through
/// `rep_periods_mapping` (hour = period offset + timestep, weighted by the
/// mapping weight); without a mapping, short representative periods are laid
/// side by side and longer ones are read as absolute hours.
struct Hours {
    year: i64,
    start: i64,
    end: i64,
    max: i64,
    hour: String,
    weight: &'static str,
    join: String,
}

impl Hours {
    fn new(run: &Run, request: &Request) -> ApiResult<Self> {
        let scalar = |sql: &str| -> ApiResult<Option<i64>> {
            Ok(run.column(sql, &[])?.first().and_then(Value::as_i64))
        };
        let year = match request.int("year")? {
            Some(year) => year,
            None => scalar("SELECT max(milestone_year) FROM ui_flow")?.unwrap_or(0),
        };
        let periods = source(
            &run.connection,
            "rep_periods_data",
            &[("milestone_year", "NULL::INTEGER"), ("num_timesteps", "NULL::INTEGER")],
        )?;
        let length = scalar(&format!("SELECT max(num_timesteps) FROM {periods} WHERE milestone_year = {year}"))?
            .unwrap_or(24);
        let mapping = source(
            &run.connection,
            "rep_periods_mapping",
            &[
                ("milestone_year", "NULL::INTEGER"),
                ("period", "NULL::INTEGER"),
                ("rep_period", "NULL::INTEGER"),
                ("weight", "NULL::DOUBLE"),
                ("scenario", "NULL::INTEGER"),
            ],
        )?;
        let timeframe = source(
            &run.connection,
            "timeframe_data",
            &[("milestone_year", "NULL::INTEGER"), ("period", "NULL::INTEGER"), ("num_timesteps", "NULL::INTEGER")],
        )?;
        let mapped = format!(
            "SELECT mapping.rep_period, mapping.weight, coalesce(offsets.offset, (mapping.period - 1) * {length}) AS offset
             FROM {mapping} AS mapping
             LEFT JOIN (SELECT period, sum(num_timesteps) OVER (ORDER BY period ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING) AS offset
                        FROM {timeframe} WHERE milestone_year = {year}) AS offsets USING (period)
             WHERE mapping.milestone_year = {year} AND mapping.weight > 0
               AND mapping.scenario IS NOT DISTINCT FROM (SELECT min(scenario) FROM {mapping} WHERE milestone_year = {year})"
        );
        let blocks = |aggregate: &str| scalar(&format!("SELECT {aggregate} FROM ui_flow WHERE milestone_year = {year}"));
        let max_period = scalar(&format!("SELECT max(period) FROM {mapping} WHERE milestone_year = {year} AND weight > 0"))?;
        let (max, hour, weight, join) = if let Some(max_period) = max_period {
            let total = scalar(&format!("SELECT sum(num_timesteps) FROM {timeframe} WHERE milestone_year = {year}"))?;
            (
                total.unwrap_or(max_period * length),
                "mapping.offset + step".to_owned(),
                "mapping.weight",
                format!("JOIN ({mapped}) AS mapping ON mapping.rep_period = src.rep_period"),
            )
        } else {
            let max_rep = blocks("max(rep_period)")?.unwrap_or(1);
            let max_end = blocks("max(time_block_end)")?.unwrap_or(24);
            if max_rep > 1 && max_end <= 24 {
                (max_rep * length, format!("(src.rep_period - 1) * {length} + step"), "1.0", String::new())
            } else {
                (max_end, "step".to_owned(), "1.0", String::new())
            }
        };
        let max = max.max(1);
        let start = request.int("startHour")?.unwrap_or(1).max(1);
        let span = request.int("hours")?.unwrap_or(72).clamp(1, max);
        Ok(Self { year, start, end: max.min(start + span - 1), max, hour, weight, join })
    }

    /// `relation` (block columns plus `value`) spread over the hours of the
    /// window, aggregated per hour as a weighted sum or a weighted mean.
    fn hourly(&self, run: &Run, relation: &str, mean: bool) -> ApiResult<Hourly> {
        let Self { year, start, end, hour, weight, join, .. } = self;
        let value = if mean { "sum(value * weight) / nullif(sum(weight), 0)" } else { "sum(value * weight)" };
        let rows = run.rows(
            &format!(
                "SELECT hour, {value} AS value FROM (
                     SELECT {hour} AS hour, src.value, {weight} AS weight
                     FROM ({relation}) AS src {join}
                     CROSS JOIN range(src.time_block_start, src.time_block_end + 1) AS generated(step)
                     WHERE src.milestone_year = {year} AND {hour} BETWEEN {start} AND {end})
                 GROUP BY hour HAVING value IS NOT NULL ORDER BY hour"
            ),
            &[],
        )?;
        Ok(rows
            .iter()
            .filter_map(|row| Some((row["hour"].as_i64()?, row["value"].as_f64()?)))
            .collect())
    }

    /// Hourly flow from `from` to `to`, scaled by `scale`.
    fn flow(&self, run: &Run, from: &Value, to: &Value, scale: f64) -> ApiResult<Hourly> {
        let relation = format!(
            "SELECT *, solution * {scale} AS value FROM ui_flow WHERE from_asset = {} AND to_asset = {}",
            sql_string(&text(from)),
            sql_string(&text(to))
        );
        self.hourly(run, &relation, false)
    }

    /// Every hour of the window, zero where `values` has no entry.
    fn dense(&self, series: &str, values: &Hourly) -> Vec<Value> {
        (self.start..=self.end)
            .map(|hour| point(hour, series, values.get(&hour).copied().unwrap_or(0.0)))
            .collect()
    }

    /// Mean shadow price of the balance constraints of `assets`. `_Post`
    /// assets fall back to their base asset when they carry no balance.
    fn prices(&self, run: &Run, assets: &[String], series: &str) -> ApiResult<Vec<Value>> {
        let duals: Vec<String> = run
            .column(
                "SELECT table_name FROM information_schema.tables WHERE table_name LIKE 'cons_balance%' ORDER BY 1",
                &[],
            )?
            .iter()
            .map(text)
            .filter_map(|table| {
                let dual = format!("dual_{}", &table["cons_".len()..]);
                let columns = table_columns(&run.connection, &table);
                let has = |name: &str| columns.iter().any(|column| column == name);
                (has(&dual) && has("asset") && has("time_block_start")).then(|| {
                    format!(
                        "SELECT asset, milestone_year, rep_period, time_block_start, time_block_end, {dual} AS dual FROM {table}"
                    )
                })
            })
            .collect();
        if duals.is_empty() || assets.is_empty() {
            return Ok(Vec::new());
        }
        let duals = duals.join(" UNION ALL ");
        let candidates = assets.iter().flat_map(|asset| [asset.as_str(), asset.strip_suffix("_Post").unwrap_or(asset)]);
        let available: Vec<String> = run
            .column(
                &format!("SELECT DISTINCT asset FROM ({duals}) WHERE asset IN ({})", sql_list(candidates)),
                &[],
            )?
            .iter()
            .map(text)
            .collect();
        let selected = assets.iter().filter_map(|asset| {
            [asset.as_str(), asset.strip_suffix("_Post").unwrap_or(asset)]
                .into_iter()
                .find(|candidate| available.iter().any(|name| name == candidate))
        });
        let relation = format!(
            "SELECT prices.*, prices.dual / nullif(coalesce(weights.weight, 1.0) * (time_block_end - time_block_start + 1)
                    * coalesce(resolution.resolution, 1.0), 0) AS value
             FROM ({duals}) AS prices
             LEFT JOIN ui_weights AS weights USING (milestone_year, rep_period)
             LEFT JOIN ui_resolution AS resolution USING (milestone_year, rep_period)
             WHERE prices.asset IN ({})",
            sql_list(selected)
        );
        Ok(self
            .hourly(run, &relation, true)?
            .into_iter()
            .map(|(hour, value)| point(hour, series, value))
            .collect())
    }
}

fn point(hour: i64, series: &str, value: f64) -> Value {
    json!({"hour": hour, "series": series, "value": value})
}

fn points<'a>(series: &'a str, values: &'a Hourly) -> impl Iterator<Item = Value> + 'a {
    values.iter().map(move |(hour, value)| point(*hour, series, *value))
}

/// Electricity load flows `(from_asset, to_asset, node, hub)`: IESA post-network
/// electricity activities, otherwise the inflows of electricity consumers.
fn loads(run: &Run) -> &'static str {
    if run.iesa {
        "SELECT from_asset, to_asset, from_asset AS hub,
                coalesce(nullif(regexp_extract(from_asset, '^act__(CL[0-9]+)_', 1), ''), 'NL') AS node
         FROM ui_topology
         WHERE from_asset LIKE 'act__%Electricity%_Post' AND carrier = 'Electricity' AND NOT coalesce(is_transport, false)"
    } else {
        "SELECT topology.from_asset, topology.to_asset, topology.to_asset AS hub, topology.to_asset AS node
         FROM ui_topology AS topology JOIN ui_asset AS asset ON asset.asset = topology.to_asset
         WHERE asset.type = 'consumer' AND regexp_matches(lower(coalesce(topology.carrier, 'electricity')), 'electric|power')"
    }
}

/// Technology id -> display name from the dataset metadata.
fn display_names(run: &Run) -> ApiResult<HashMap<String, String>> {
    Ok(run
        .rows(
            &format!("SELECT id, name FROM {} WHERE id IS NOT NULL AND name <> ''", run.catalog.technologies),
            &[],
        )?
        .iter()
        .map(|row| (text(&row["id"]), text(&row["name"])))
        .collect())
}

/// `(commodity, unit)` of an activity asset.
fn descriptor(run: &Run, asset: &str) -> ApiResult<(String, String)> {
    let rows = run.rows(
        &format!("SELECT name, label, units FROM {} WHERE asset = ? LIMIT 1", run.catalog.activities),
        &[&asset],
    )?;
    let Some(row) = rows.first() else {
        return Ok(("Commodity".to_owned(), "units".to_owned()));
    };
    let commodity = match text(&row["label"]) {
        label if label.is_empty() || label == "NA" => {
            let name = text(&row["name"]);
            let digits = name.strip_prefix("CL").map(|rest| rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len());
            match digits {
                Some(digits) if digits > 0 && name[2 + digits..].starts_with('_') => name[3 + digits..].to_owned(),
                _ => name,
            }
        }
        label => label,
    };
    Ok((commodity, clean_unit(&row["units"])))
}

fn price_unit(run: &Run, unit: &str) -> String {
    format!("{}/{unit}", if run.iesa { "MEUR" } else { "cost" })
}

pub(super) fn options(run: &Run, _: &Request) -> ApiResult {
    let names = display_names(run)?;
    let mut technologies = vec![json!({"technology": POWER_LOAD, "family": "Power load", "name": "Total power load"})];
    for (stem, family) in CONTRACTS {
        if let Some(source) = run.scan(stem) {
            for technology in run.column(
                &format!("SELECT DISTINCT CAST(technology AS VARCHAR) FROM {source} WHERE technology IS NOT NULL ORDER BY 1"),
                &[],
            )? {
                let technology = text(&technology);
                let name = names.get(&technology).cloned().unwrap_or_else(|| technology.clone());
                technologies.push(json!({"technology": technology, "family": family, "name": name}));
            }
        }
    }
    if run.scan(CONTRACTS[0].0).is_none() {
        for asset in run.column("SELECT asset FROM ui_asset WHERE type = 'storage' ORDER BY asset", &[])? {
            technologies.push(json!({"technology": asset, "family": STORAGE_FAMILY, "name": asset}));
        }
    }
    let total = if run.iesa { "Netherlands total" } else { "System total" };
    let mut nodes = vec![json!({"id": "__all__", "name": total})];
    for node in run.column(&format!("SELECT DISTINCT node FROM ({}) ORDER BY node", loads(run)), &[])? {
        nodes.push(json!({"id": node, "name": node}));
    }
    Ok(json!({"technologies": technologies, "nodes": nodes}))
}

/// Reference and flexible power load of one node or of the whole system. The
/// reference undoes the IESA shifting and EV contracts of the node's hubs.
fn power_load(run: &Run, hours: &Hours, node: &str) -> ApiResult {
    let filter = if node == "__all__" { String::new() } else { format!(" WHERE node = {}", sql_string(node)) };
    let selected = format!("SELECT * FROM ({}){filter}", loads(run));
    let hubs: Vec<String> = run
        .column(&format!("SELECT DISTINCT hub FROM ({selected}) ORDER BY hub"), &[])?
        .iter()
        .map(text)
        .collect();
    let actual = hours.hourly(
        run,
        &format!(
            "SELECT flow.*, flow.solution AS value FROM ui_flow AS flow
             SEMI JOIN ({selected}) AS loads USING (from_asset, to_asset)"
        ),
        false,
    )?;
    let contracts: Vec<String> = ["iesa-shifting-flows", "iesa-ev-flows"]
        .iter()
        .filter_map(|stem| run.scan(stem))
        .map(|source| {
            format!(
                "SELECT CAST(baseline_from_asset AS VARCHAR) AS baseline_from, CAST(baseline_to_asset AS VARCHAR) AS baseline_to,
                        CAST(flex_from_asset AS VARCHAR) AS flex_from, CAST(flex_to_asset AS VARCHAR) AS flex_to,
                        CAST(baseline_ratio AS DOUBLE) AS ratio
                 FROM {source} WHERE TRY_CAST(milestone_year AS BIGINT) = {}",
                hours.year
            )
        })
        .collect();
    let adjustment = if contracts.is_empty() || hubs.is_empty() {
        Hourly::new()
    } else {
        hours.hourly(
            run,
            &format!(
                "SELECT flow.*,
                        CASE WHEN flow.from_asset = contract.flex_from AND flow.to_asset = contract.flex_to THEN -flow.solution
                             ELSE flow.solution * contract.ratio END AS value
                 FROM ui_flow AS flow
                 JOIN ({}) AS contract
                   ON (flow.from_asset = contract.flex_from AND flow.to_asset = contract.flex_to)
                   OR (flow.from_asset = contract.baseline_from AND flow.to_asset = contract.baseline_to)
                 WHERE contract.flex_from IN ({})",
                contracts.join(" UNION ALL "),
                sql_list(hubs.iter().map(String::as_str))
            ),
            false,
        )?
    };
    let reference: Hourly = (hours.start..=hours.end)
        .map(|hour| (hour, actual.get(&hour).unwrap_or(&0.0) + adjustment.get(&hour).unwrap_or(&0.0)))
        .collect();
    let mut rows = hours.dense("Reference", &reference);
    rows.extend(hours.dense("Flexible Operation", &actual));
    rows.sort_by_key(|row| row["hour"].as_i64());
    let (_, unit) = match hubs.first() {
        Some(hub) => descriptor(run, hub)?,
        None => (String::new(), "units".to_owned()),
    };
    let price_label = if node == "__all__" { "Mean regional electricity price" } else { "Electricity price" };
    let title = match node {
        "__all__" if run.iesa => "Netherlands total power load".to_owned(),
        "__all__" => "System total power load".to_owned(),
        node => format!("{node} total power load"),
    };
    Ok(json!({
        "technology": title, "name": title, "family": "Power load", "node": node,
        "year": hours.year, "startHour": hours.start, "endHour": hours.end, "maxHour": hours.max,
        "rows": rows, "prices": hours.prices(run, &hubs, price_label)?,
        "flowUnit": format!("{unit}/h"), "priceLabel": price_label, "priceUnit": price_unit(run, &unit),
    }))
}

fn efficiency(value: &Value) -> f64 {
    let value = value.as_f64().or_else(|| text(value).parse().ok()).unwrap_or(1.0);
    if value > 0.0 {
        value
    } else {
        1.0
    }
}

/// Storage level rebuilt from the flows, restarting every cycle window of the
/// contract and shifted so that each window's minimum is zero.
fn state_of_charge(hours: &Hours, contract: &Value, charged: &Hourly, discharged: &Hourly) -> Vec<Value> {
    let (charge_efficiency, discharge_efficiency) =
        (efficiency(&contract["charge_efficiency"]), efficiency(&contract["discharge_efficiency"]));
    let range = text(&contract["flex_range"]).to_lowercase();
    let cycle = if range.contains("week") {
        168
    } else if range.contains("month") {
        730
    } else if range.contains("year") {
        i64::MAX
    } else {
        24
    };
    let hours: Vec<i64> = (hours.start..=hours.end).collect();
    hours
        .chunks(usize::try_from(cycle).unwrap_or(usize::MAX))
        .flat_map(|window| {
            let mut level = 0.0;
            let levels: Vec<(i64, f64)> = window
                .iter()
                .map(|hour| {
                    level += charge_efficiency * charged.get(hour).unwrap_or(&0.0)
                        - discharged.get(hour).unwrap_or(&0.0) / discharge_efficiency;
                    (*hour, level)
                })
                .collect();
            let offset = levels.iter().map(|(_, level)| *level).fold(f64::INFINITY, f64::min);
            levels.into_iter().map(move |(hour, level)| point(hour, "State of charge", level - offset))
        })
        .collect()
}

/// Rows and price asset of the technology's contract for the year, if any.
fn contract_rows(run: &Run, hours: &Hours, stem: &str, technology: &str) -> ApiResult<Option<(Vec<Value>, Value)>> {
    let Some(source) = run.scan(stem) else { return Ok(None) };
    let contracts = run.rows(
        &format!(
            "SELECT * FROM {source} WHERE CAST(technology AS VARCHAR) = ? AND TRY_CAST(milestone_year AS BIGINT) = ? LIMIT 1"
        ),
        &[&technology, &hours.year],
    )?;
    let Some(contract) = contracts.first() else { return Ok(None) };
    let flow = |from: &str, to: &str, scale: f64| hours.flow(run, &contract[from], &contract[to], scale);
    let mut rows = Vec::new();
    let price_asset = match stem {
        "iesa-storage-windows" => {
            let charged = flow("charge_from_asset", "charge_to_asset", 1.0)?;
            let discharged = flow("discharge_from_asset", "discharge_to_asset", 1.0)?;
            rows.extend(charged.iter().map(|(hour, value)| point(*hour, "Charging", -value)));
            rows.extend(points("Discharging", &discharged));
            rows.extend(state_of_charge(hours, contract, &charged, &discharged));
            "discharge_to_asset"
        }
        "iesa-shedding-flows" => {
            rows.extend(points("Actual output", &flow("from_asset", "to_asset", 1.0)?));
            "to_asset"
        }
        "iesa-chp-flows" => {
            let (commodity, _) = descriptor(run, &text(&contract["reference_to_asset"]))?;
            rows.extend(points(&format!("{commodity} output"), &flow("reference_from_asset", "reference_to_asset", 1.0)?));
            rows.extend(points("Electricity output", &flow("electricity_from_asset", "electricity_to_asset", 1.0)?));
            "electricity_to_asset"
        }
        _ => {
            let ratio = contract["baseline_ratio"].as_f64().unwrap_or(1.0);
            rows.extend(points("Reference", &flow("baseline_from_asset", "baseline_to_asset", ratio)?));
            rows.extend(points("Flexible Operation", &flow("flex_from_asset", "flex_to_asset", 1.0)?));
            "flex_from_asset"
        }
    };
    Ok(Some((rows, contract[price_asset].clone())))
}

/// Charging, discharging and modelled storage level of a storage asset.
fn storage_rows(run: &Run, hours: &Hours, asset: &str) -> ApiResult<(Vec<Value>, Value)> {
    let flows = |column: &str| {
        hours.hourly(
            run,
            &format!("SELECT *, solution AS value FROM ui_flow WHERE {column} = {}", sql_string(asset)),
            false,
        )
    };
    let levels = source(
        &run.connection,
        "var_storage_level_intra_rep_period",
        &[[("asset", "NULL::VARCHAR"), ("solution", "NULL::DOUBLE")].as_slice(), &BLOCK_COLUMNS].concat(),
    )?;
    let level = hours.hourly(
        run,
        &format!("SELECT *, solution AS value FROM {levels} WHERE asset = {}", sql_string(asset)),
        true,
    )?;
    let mut rows: Vec<Value> = flows("to_asset")?.iter().map(|(hour, value)| point(*hour, "Charging", -value)).collect();
    rows.extend(points("Discharging", &flows("from_asset")?));
    rows.extend(points("State of charge", &level));
    let outlet = run.column(
        "SELECT to_asset FROM ui_topology WHERE from_asset = ? ORDER BY to_asset LIMIT 1",
        &[&asset],
    )?;
    Ok((rows, outlet.into_iter().next().unwrap_or(Value::Null)))
}

pub(super) fn flexibility(run: &Run, request: &Request) -> ApiResult {
    let technology = request.required("technology")?;
    let hours = Hours::new(run, request)?;
    if technology == POWER_LOAD {
        return power_load(run, &hours, request.param("node").unwrap_or("__all__"));
    }
    // Shifting and EV contracts take precedence, as in the Julia UI.
    let mut found = None;
    for (stem, family) in [CONTRACTS[1], CONTRACTS[2], CONTRACTS[0], CONTRACTS[3], CONTRACTS[4]] {
        if let Some(result) = contract_rows(run, &hours, stem, technology)? {
            found = Some((family, result));
            break;
        }
    }
    let is_storage = !run
        .column("SELECT 1 FROM ui_asset WHERE asset = ? AND type = 'storage'", &[&technology])?
        .is_empty();
    let (family, (mut rows, price_asset)) = match found {
        Some(found) => found,
        None if is_storage => (STORAGE_FAMILY, storage_rows(run, &hours, technology)?),
        None => ("", (Vec::new(), Value::Null)),
    };
    rows.sort_by_key(|row| row["hour"].as_i64());
    let price_asset = text(&price_asset);
    let (commodity, unit) = descriptor(run, &price_asset)?;
    let price_label = format!("{commodity} price");
    let prices = if price_asset.is_empty() {
        Vec::new()
    } else {
        hours.prices(run, &[price_asset], &price_label)?
    };
    let name = display_names(run)?.remove(technology).unwrap_or_else(|| technology.to_owned());
    Ok(json!({
        "technology": technology, "name": name, "family": family,
        "year": hours.year, "startHour": hours.start, "endHour": hours.end, "maxHour": hours.max,
        "rows": rows, "prices": prices,
        "flowUnit": format!("{unit}/h"), "priceLabel": price_label, "priceUnit": price_unit(run, &unit),
    }))
}
