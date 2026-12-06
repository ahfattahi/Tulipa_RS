//! Result endpoints over a finished run's `results.duckdb`.
//!
//! Every handler reads the `ui_*` temporary views created when the run is
//! opened, so missing model tables degrade to empty relations instead of SQL
//! errors. The IESA-specific views (emissions, energy indicators, VRES maps,
//! flexibility contracts) additionally read the run's input dataset folder.

mod emissions;
mod flexibility;
mod indicators;
mod network;

use std::path::PathBuf;
use std::sync::Arc;

use duckdb::{Connection, ToSql};
use serde_json::{json, Value};

use crate::api::Request;
use crate::input_review::{catalog, relation, scan, Catalog};
use crate::state::AppState;
use crate::util::{first_row, query_rows, sql_string, table_columns, table_exists, ApiResult};

pub fn handle(state: &Arc<AppState>, request: &Request) -> Option<ApiResult> {
    let handler: fn(&Run, &Request) -> ApiResult = match request.path.as_str() {
        "/api/overview" => overview,
        "/api/dispatch" => dispatch,
        "/api/network" => network::network,
        "/api/flexibility/options" => flexibility::options,
        "/api/flexibility" => flexibility::flexibility,
        "/api/metadata" => metadata,
        "/api/activity-balance" => activity_balance,
        "/api/emissions" => emissions::emissions,
        "/api/solver-stats" => solver_stats,
        _ => return None,
    };
    Some(Run::open(state, request).and_then(|run| handler(&run, request)))
}

struct Run {
    connection: Connection,
    summary: Value,
    /// Input dataset folder recorded in `run_summary`, when it still exists.
    dataset: Option<PathBuf>,
    catalog: Catalog,
    /// IESA-derived models name their assets `tech__*` and `act__*`.
    iesa: bool,
}

impl Run {
    fn open(state: &AppState, request: &Request) -> ApiResult<Self> {
        let connection = state.open_run(request.required("run")?)?;
        let summary = table_row(&connection, "run_summary")?;
        let dataset = summary["input_dir"]
            .as_str()
            .map(PathBuf::from)
            .filter(|path| path.is_dir());
        create_views(&connection)?;
        let catalog = catalog(&connection, dataset.as_deref(), "ui_asset")?;
        let iesa = !query_rows(
            &connection,
            "SELECT 1 FROM ui_flow WHERE starts_with(from_asset, 'tech__') OR starts_with(from_asset, 'act__') LIMIT 1",
            &[],
        )?
        .is_empty();
        Ok(Self {
            connection,
            summary,
            dataset,
            catalog,
            iesa,
        })
    }

    fn rows(&self, sql: &str, params: &[&dyn ToSql]) -> ApiResult<Vec<Value>> {
        query_rows(&self.connection, sql, params)
    }

    /// First column of each row.
    fn column(&self, sql: &str, params: &[&dyn ToSql]) -> ApiResult<Vec<Value>> {
        Ok(self
            .rows(sql, params)?
            .into_iter()
            .filter_map(|row| row.as_object().and_then(|row| row.values().next().cloned()))
            .collect())
    }

    /// Dataset file by stem, see [`scan`].
    fn scan(&self, stem: &str) -> Option<String> {
        self.dataset.as_deref().and_then(|root| scan(root, stem, false))
    }

    fn has_table(&self, name: &str) -> bool {
        table_exists(&self.connection, name)
    }
}

/// First row of `table`, or `{}` when the table is absent or empty.
fn table_row(connection: &Connection, table: &str) -> ApiResult {
    if table_exists(connection, table) {
        first_row(connection, &format!("SELECT * FROM {table} LIMIT 1"))
    } else {
        Ok(json!({}))
    }
}

/// `table` with typed defaults for missing columns, or an empty relation.
fn source(connection: &Connection, table: &str, columns: &[(&str, &str)]) -> ApiResult<String> {
    relation(connection, table_exists(connection, table).then_some(table), columns)
}

const BLOCK_COLUMNS: [(&str, &str); 4] = [
    ("milestone_year", "NULL::INTEGER"),
    ("rep_period", "NULL::INTEGER"),
    ("time_block_start", "NULL::INTEGER"),
    ("time_block_end", "NULL::INTEGER"),
];

/// Available units per vintage: initial units plus invested minus decommissioned
/// units, summed over every `expr_available_<kind>_units_*` table of the model.
fn units_query(connection: &Connection, kind: &str, keys: &[&str], initial: &str) -> ApiResult<String> {
    let id_solution = [("id", "NULL::BIGINT"), ("solution", "NULL::DOUBLE")];
    let investment = source(connection, &format!("var_{kind}s_investment"), &id_solution)?;
    let decommission = source(connection, &format!("var_{kind}s_decommission"), &id_solution)?;
    let tables = query_rows(
        connection,
        "SELECT table_name FROM information_schema.tables WHERE table_name LIKE ? ORDER BY table_name",
        &[&format!("expr_available_{kind}_units%")],
    )?;
    let keys = keys.join(", ");
    let parts: Vec<String> = tables
        .iter()
        .filter_map(|row| row["table_name"].as_str())
        .map(|table| {
            let columns = table_columns(connection, table);
            let has = |name: &str| columns.iter().any(|column| column == name);
            let invested = if has("var_investment_indices") {
                "var_investment_indices"
            } else if has("var_investment_id") {
                "CASE WHEN var_investment_id IS NULL THEN []::BIGINT[] ELSE [var_investment_id] END"
            } else {
                "[]::BIGINT[]"
            };
            let decommissioned = if has("var_decommission_indices") {
                "var_decommission_indices"
            } else {
                "[]::BIGINT[]"
            };
            let initial = if has(initial) { initial } else { "0" };
            let total = |indices: &str, variables: &str| {
                format!(
                    "(SELECT unit.id, sum(variable.solution) AS total
                      FROM (SELECT id, unnest({indices}) AS variable_id FROM {table}) AS unit
                      JOIN {variables} AS variable ON variable.id = unit.variable_id GROUP BY unit.id)"
                )
            };
            format!(
                "SELECT {keys}, milestone_year, commission_year,
                        coalesce({initial}, 0) + coalesce(invested.total, 0) - coalesce(decommissioned.total, 0) AS units
                 FROM {table}
                 LEFT JOIN {} AS invested USING (id)
                 LEFT JOIN {} AS decommissioned USING (id)",
                total(invested, &investment),
                total(decommissioned, &decommission),
            )
        })
        .collect();
    if parts.is_empty() {
        let keys: String = keys.split(", ").map(|key| format!("NULL::VARCHAR AS {key}, ")).collect();
        return Ok(format!(
            "SELECT {keys}NULL::INTEGER AS milestone_year, NULL::INTEGER AS commission_year, NULL::DOUBLE AS units WHERE false"
        ));
    }
    Ok(parts.join(" UNION ALL "))
}

/// Normalized views shared by all result endpoints.
///
/// `ui_annual_flow.value` is the flow integrated over the year: rate x block
/// length x resolution x representative-period weight.
fn create_views(connection: &Connection) -> ApiResult<()> {
    let text = "NULL::VARCHAR";
    let number = "NULL::DOUBLE";
    let flow_columns: Vec<(&str, &str)> = [("from_asset", text), ("to_asset", text), ("solution", number)]
        .into_iter()
        .chain(BLOCK_COLUMNS)
        .collect();
    let flow = source(connection, "var_flow", &flow_columns)?;
    let weights = if table_exists(connection, "rep_periods_mapping") {
        let scenarios = match table_columns(connection, "rep_periods_mapping").iter().any(|c| c == "scenario") {
            true => "greatest(count(DISTINCT scenario), 1)",
            false => "1",
        };
        format!(
            "SELECT milestone_year, rep_period, sum(weight) / {scenarios} AS weight
             FROM rep_periods_mapping GROUP BY milestone_year, rep_period"
        )
    } else {
        "WITH periods AS (
             SELECT milestone_year, rep_period, max(time_block_end) AS period_end
             FROM ui_flow GROUP BY milestone_year, rep_period
         ), years AS (
             SELECT milestone_year, max(period_end) AS max_end, count(*) AS periods
             FROM periods GROUP BY milestone_year
         )
         SELECT milestone_year, rep_period,
                CASE WHEN max_end > 24 THEN 1.0 ELSE 365.0 / periods END AS weight
         FROM periods JOIN years USING (milestone_year)"
            .to_owned()
    };
    let resolution = source(
        connection,
        "rep_periods_data",
        &[("milestone_year", "NULL::INTEGER"), ("rep_period", "NULL::INTEGER"), ("resolution", "1.0")],
    )?;
    let asset = source(connection, "asset", &[("asset", text), ("type", text), ("capacity", number)])?;
    let topology = source(
        connection,
        "flow",
        &[
            ("from_asset", text),
            ("to_asset", text),
            ("carrier", text),
            ("is_transport", "false"),
            ("capacity", number),
        ],
    )?;
    let commission = source(
        connection,
        "asset_commission",
        &[
            ("asset", text),
            ("commission_year", "NULL::INTEGER"),
            ("investment_cost", number),
            ("fixed_cost", number),
            ("investment_limit", number),
            ("investment_max_limit", number),
        ],
    )?;
    let investment = source(
        connection,
        "var_assets_investment",
        &[("asset", text), ("milestone_year", "NULL::INTEGER"), ("capacity", number), ("solution", number)],
    )?;
    let asset_units = units_query(connection, "asset", &["asset"], "initial_units")?;
    let flow_units = units_query(connection, "flow", &["from_asset", "to_asset"], "initial_export_units")?;
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TEMP VIEW ui_flow AS
             SELECT from_asset, to_asset, milestone_year, rep_period, time_block_start, time_block_end, solution FROM {flow};
         CREATE OR REPLACE TEMP VIEW ui_weights AS {weights};
         CREATE OR REPLACE TEMP VIEW ui_resolution AS
             SELECT milestone_year, rep_period, any_value(resolution) AS resolution FROM {resolution} GROUP BY ALL;
         CREATE OR REPLACE TEMP VIEW ui_annual_flow AS
             SELECT from_asset, to_asset, milestone_year, sum(solution * hours) AS value,
                    sum(greatest(solution, 0) * hours) AS forward, sum(greatest(-solution, 0) * hours) AS reverse
             FROM (SELECT flow.*, (time_block_end - time_block_start + 1) * coalesce(resolution, 1.0) * coalesce(weight, 1.0) AS hours
                   FROM ui_flow AS flow
                   LEFT JOIN ui_weights USING (milestone_year, rep_period)
                   LEFT JOIN ui_resolution USING (milestone_year, rep_period))
             GROUP BY ALL;
         CREATE OR REPLACE TEMP VIEW ui_asset AS SELECT asset, type, capacity FROM {asset};
         CREATE OR REPLACE TEMP VIEW ui_topology AS SELECT from_asset, to_asset, carrier, is_transport, capacity FROM {topology};
         CREATE OR REPLACE TEMP VIEW ui_commission AS
             SELECT asset, commission_year, investment_cost, fixed_cost, investment_limit, investment_max_limit FROM {commission};
         CREATE OR REPLACE TEMP VIEW ui_investment AS
             SELECT variable.asset, variable.milestone_year, variable.solution AS units_invested,
                    variable.solution * coalesce(variable.capacity, asset.capacity, 0) * coalesce(commission.investment_cost, 0) AS investment_cost
             FROM {investment} AS variable
             LEFT JOIN ui_asset AS asset USING (asset)
             LEFT JOIN ui_commission AS commission
               ON commission.asset = variable.asset AND commission.commission_year = variable.milestone_year;
         CREATE OR REPLACE TEMP VIEW ui_units AS {asset_units};
         CREATE OR REPLACE TEMP VIEW ui_flow_units AS {flow_units};"
    ))?;
    Ok(())
}

fn overview(run: &Run, _: &Request) -> ApiResult {
    let costs = if run.has_table("obj_breakdown") {
        run.rows(
            "SELECT name, value FROM obj_breakdown WHERE name <> 'iesa_adapter_cost' ORDER BY abs(value) DESC",
            &[],
        )?
    } else {
        Vec::new()
    };
    let investments = run.rows(
        "SELECT asset, milestone_year, units_invested, investment_cost FROM ui_investment
         WHERE abs(units_invested) > 1e-8
         ORDER BY abs(investment_cost) DESC, abs(units_invested) DESC LIMIT 80",
        &[],
    )?;
    let assets = "(SELECT from_asset AS asset FROM ui_flow UNION SELECT to_asset FROM ui_flow)";
    let mut hubs = run.column(
        &format!("SELECT asset FROM {assets} WHERE starts_with(asset, 'act__') ORDER BY asset"),
        &[],
    )?;
    if hubs.is_empty() {
        hubs = run.column(
            &format!("SELECT asset FROM {assets} JOIN ui_asset USING (asset) WHERE type IN ('hub', 'consumer') ORDER BY asset"),
            &[],
        )?;
    }
    let years: Vec<i64> = run
        .column("SELECT DISTINCT milestone_year FROM ui_flow WHERE milestone_year IS NOT NULL ORDER BY 1", &[])?
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    let rep_periods = run.column(
        "SELECT DISTINCT rep_period FROM ui_flow WHERE rep_period IS NOT NULL ORDER BY 1",
        &[],
    )?;
    let settings = solver_settings(run)?;
    let has_solution = run.summary["objective"].as_f64().is_some_and(f64::is_finite)
        || run.column("SELECT count(solution) > 0 FROM ui_flow", &[])?.first() == Some(&Value::Bool(true));
    Ok(json!({
        "summary": run.summary,
        "timing": table_row(&run.connection, "timing_summary")?,
        "costs": costs,
        "investments": investments,
        "hubs": hubs,
        "years": years,
        "repPeriods": rep_periods,
        "solverSettings": settings,
        "energyIndicators": indicators::energy_indicators(run)?,
        "multiYear": years.len() > 1,
        "hasSolution": has_solution,
        "milestone": milestone(run, years.len())?,
    }))
}

/// Per-milestone-year costs, investments and installed capacity.
///
/// Costs are recomputed from the solution without discounting, so they do not
/// add up to the (discounted) objective.
fn milestone(run: &Run, years: usize) -> ApiResult {
    if years < 2 {
        return Ok(json!({"available": false, "costs": [], "investments": [], "capacity": []}));
    }
    let connection = &run.connection;
    let flow_keys = [("from_asset", "NULL::VARCHAR"), ("to_asset", "NULL::VARCHAR")];
    let flow_milestone = source(
        connection,
        "flow_milestone",
        &[&flow_keys[..], &[("milestone_year", "NULL::INTEGER"), ("operational_cost", "0.0"), ("commodity_price", "0.0")]].concat(),
    )?;
    let flow_commission = source(
        connection,
        "flow_commission",
        &[&flow_keys[..], &[("commission_year", "NULL::INTEGER"), ("producer_efficiency", "1.0")]].concat(),
    )?;
    let costs = run.rows(
        &format!(
            "WITH investment AS (
                 SELECT milestone_year, sum(investment_cost) AS value FROM ui_investment GROUP BY ALL
             ), fixed AS (
                 SELECT units.milestone_year, sum(units.units * coalesce(asset.capacity, 0) * coalesce(commission.fixed_cost, 0)) AS value
                 FROM ui_units AS units
                 LEFT JOIN ui_asset AS asset USING (asset)
                 LEFT JOIN ui_commission AS commission
                   ON commission.asset = units.asset AND commission.commission_year = units.commission_year
                 GROUP BY ALL
             ), operational AS (
                 SELECT flow.milestone_year,
                        sum(flow.value * (coalesce(cost.operational_cost, 0)
                            + coalesce(cost.commodity_price, 0) / coalesce(nullif(efficiency.producer_efficiency, 0), 1))) AS value
                 FROM ui_annual_flow AS flow
                 LEFT JOIN {flow_milestone} AS cost USING (from_asset, to_asset, milestone_year)
                 LEFT JOIN {flow_commission} AS efficiency
                   ON efficiency.from_asset = flow.from_asset AND efficiency.to_asset = flow.to_asset
                  AND efficiency.commission_year = flow.milestone_year
                 GROUP BY ALL
             )
             SELECT milestone_year AS year, coalesce(investment.value, 0) AS investment,
                    coalesce(fixed.value, 0) AS fixed, coalesce(operational.value, 0) AS operational
             FROM (SELECT DISTINCT milestone_year FROM ui_flow WHERE milestone_year IS NOT NULL)
             LEFT JOIN investment USING (milestone_year)
             LEFT JOIN fixed USING (milestone_year)
             LEFT JOIN operational USING (milestone_year)
             ORDER BY year"
        ),
        &[],
    )?;
    let investments = run.rows(
        "WITH investment AS (
             SELECT asset, milestone_year AS year, sum(coalesce(investment_cost, 0)) AS cost,
                    sum(coalesce(units_invested, 0)) AS units
             FROM ui_investment GROUP BY ALL
         ), ranked AS (
             SELECT asset, sum(cost) AS total FROM investment GROUP BY asset
             HAVING total > 1e-6 ORDER BY total DESC LIMIT 14
         )
         SELECT investment.asset, investment.year, investment.cost, investment.units, ranked.total
         FROM investment JOIN ranked USING (asset)
         ORDER BY ranked.total DESC, investment.year",
        &[],
    )?;
    let capacity = run.rows(
        "WITH capacity AS (
             SELECT asset, milestone_year AS year, sum(units) AS units FROM ui_units GROUP BY ALL
         ), ranked AS (
             SELECT asset, max(units) - min(units) AS swing, max(units) AS peak
             FROM capacity GROUP BY asset
             HAVING peak > 1e-8 ORDER BY swing DESC, peak DESC LIMIT 14
         )
         SELECT capacity.asset, capacity.year, capacity.units, ranked.swing
         FROM capacity JOIN ranked USING (asset)
         ORDER BY ranked.swing DESC, ranked.peak DESC, capacity.year",
        &[],
    )?;
    Ok(json!({
        "available": !investments.is_empty() || !capacity.is_empty(),
        "costs": costs,
        "investments": investments,
        "capacity": capacity,
    }))
}

fn solver_settings(run: &Run) -> ApiResult<Vec<Value>> {
    if !run.has_table("solver_settings") {
        return Ok(Vec::new());
    }
    run.rows("SELECT attribute, value FROM solver_settings ORDER BY attribute", &[])
}

fn dispatch(run: &Run, request: &Request) -> ApiResult {
    let Some(hub) = request.param("hub") else {
        return Ok(json!({"hub": "", "rows": []}));
    };
    let year = request.int("year")?;
    let rep_period = request.int("repPeriod")?;
    let filter = "($2::BIGINT IS NULL OR milestone_year = $2) AND ($3::BIGINT IS NULL OR rep_period = $3)";
    let rows = run.rows(
        &format!(
            "SELECT time_block_start AS timestep, rep_period, from_asset AS series, solution AS value, 'supply' AS direction
             FROM ui_flow WHERE to_asset = $1 AND {filter}
             UNION ALL
             SELECT time_block_start AS timestep, rep_period, to_asset AS series, -solution AS value, 'demand' AS direction
             FROM ui_flow WHERE from_asset = $1 AND {filter}
             ORDER BY rep_period, timestep, series"
        ),
        &[&hub, &year, &rep_period],
    )?;
    Ok(json!({"hub": hub, "rows": rows}))
}

/// Technology and activity descriptions; generic datasets list producers,
/// conversions and storage as technologies and hubs and consumers as activities.
fn metadata(run: &Run, _: &Request) -> ApiResult {
    let catalog = &run.catalog;
    Ok(json!({
        "technologies": run.rows(&format!(
            "SELECT id, asset, name, sector, subsector, flexibility_type, units, process_type
             FROM {} ORDER BY name, id",
            catalog.technologies
        ), &[])?,
        "activities": run.rows(&format!(
            "SELECT name, asset, units, activity_type, node, label, emission_target_bin FROM {} ORDER BY name",
            catalog.activities
        ), &[])?,
    }))
}

fn activity_balance(run: &Run, request: &Request) -> ApiResult {
    let activities = run.rows(
        &format!("SELECT asset, name, units, node FROM {} ORDER BY name", run.catalog.activities),
        &[],
    )?;
    let Some(activity) = request.param("activity") else {
        return Ok(json!({"activities": activities, "selected": "", "rows": []}));
    };
    let rows = run.rows(
        "SELECT from_asset, to_asset, milestone_year, value,
                CASE WHEN to_asset = $1 THEN 'in' ELSE 'out' END AS direction,
                CASE WHEN to_asset = $1 THEN from_asset ELSE to_asset END AS counterparty
         FROM ui_annual_flow WHERE from_asset = $1 OR to_asset = $1
         ORDER BY abs(value) DESC",
        &[&activity],
    )?;
    Ok(json!({"activities": activities, "selected": activity, "rows": rows}))
}

/// Capture groups of the last match of `pattern` (RE2 syntax) in `text`.
fn last_match(connection: &Connection, text: &str, pattern: &str, groups: usize) -> ApiResult<Option<Vec<String>>> {
    let pattern = sql_string(pattern);
    let fields: Vec<String> = (1..=groups)
        .map(|group| format!("regexp_extract_all($1, {pattern}, {group})[-1]"))
        .collect();
    let values = connection.query_row(&format!("SELECT {}", fields.join(", ")), [text], |row| {
        (0..groups).map(|index| row.get::<_, Option<String>>(index)).collect::<Result<Vec<_>, _>>()
    })?;
    Ok(values.into_iter().collect())
}

fn solver_stats(run: &Run, request: &Request) -> ApiResult {
    let connection = &run.connection;
    let timing = table_row(connection, "timing_summary")?;
    let log = table_row(connection, "gurobi_log")?;
    let settings = solver_settings(run)?;
    let text = log["log_text"].as_str().unwrap_or_default();
    // Gurobi pattern first, then HiGHS.
    let capture = |patterns: &[&str], groups: usize| -> ApiResult<Option<Vec<String>>> {
        for pattern in patterns {
            if let Some(found) = last_match(connection, text, pattern, groups)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    };
    let integer = |value: &str| value.parse::<i64>().map_or(Value::Null, Value::from);
    let seconds = |value: &str| value.parse::<f64>().ok();
    let matrix = |patterns: &[&str], fallback: [&Value; 2]| -> ApiResult {
        Ok(match capture(patterns, 3)? {
            Some(found) => json!({"rows": integer(&found[0]), "columns": integer(&found[1]), "nonzeros": integer(&found[2])}),
            None => json!({"rows": fallback[0], "columns": fallback[1], "nonzeros": null}),
        })
    };
    let original = matrix(
        &[
            r"Optimize a model with (\d+) rows, (\d+) columns and (\d+) nonzeros",
            r"(?:MIP|LP)\s+has\s+(\d+) rows; (\d+) cols; (\d+) nonzeros",
        ],
        [&run.summary["model_structural_constraints"], &run.summary["model_variables"]],
    )?;
    let presolved = matrix(
        &[
            r"Presolved: (\d+) rows, (\d+) columns, (\d+) nonzeros",
            r"(?i)presolve\s*:?\s*reductions: rows (\d+)\([^)]*\); columns (\d+)\([^)]*\); (?:nonzeros|elements) (\d+)",
        ],
        [&Value::Null, &Value::Null],
    )?;
    let presolve = capture(&[r"Presolve time: ([\d.]+)s", r"([\d.]+) \(Presolve\)"], 1)?.and_then(|found| seconds(&found[0]));
    let barrier = capture(
        &[r"Barrier solved model in (\d+) iterations and ([\d.]+) seconds \(([\d.]+) work units\)"],
        3,
    )?;
    let crossover = capture(&[r"Crossover time: ([\d.]+) seconds"], 1)?
        .and_then(|found| seconds(&found[0]))
        .or_else(|| {
            settings
                .iter()
                .any(|row| row["attribute"] == "Crossover" && row["value"] == "0")
                .then_some(0.0)
        });
    let status = capture(
        &[
            r"(?m)^((?:Optimal solution found|Model is |Time limit reached|Infeasible model)[^\n]*)",
            r"(?m)^\s*(?:Model status\s*:|Status)\s+([^\n]+?)\s*$",
        ],
        1,
    )?;
    let timing_value = |key: &str| timing[key].as_f64();
    let barrier_seconds = barrier.as_ref().and_then(|found| seconds(&found[1]));
    let problem_build = timing_value("problem_build_sec").or_else(|| {
        let parts: Vec<f64> = ["prepare_data_sec", "populate_defaults_sec", "create_problem_sec", "create_model_sec"]
            .iter()
            .filter_map(|key| timing_value(key))
            .collect();
        (!parts.is_empty()).then(|| parts.iter().sum())
    });
    let solve = timing_value("solve_sec");
    let known = presolve.unwrap_or(0.0) + barrier_seconds.unwrap_or(0.0) + crossover.unwrap_or(0.0);
    let solver = match (&run.summary["solver"], &log["solver"]) {
        (Value::String(name), _) | (_, Value::String(name)) => name.clone(),
        _ => String::new(),
    };
    Ok(json!({
        "matrix": {"original": original, "presolved": presolved},
        "timing": {
            "load": timing_value("load_sec"),
            "clustering": timing_value("cluster_sec"),
            "problemBuild": problem_build,
            "presolve": presolve,
            "barrier": barrier_seconds,
            "crossover": crossover,
            "solverOther": solve.map(|solve| (solve - known).max(0.0)),
            "postProcessing": timing_value("postprocess_sec"),
            "dataWriting": timing_value("save_sec"),
            "solve": solve,
            "total": timing_value("total_sec"),
        },
        "settings": settings,
        "solver": solver,
        "barrierIterations": barrier.as_ref().map_or(Value::Null, |found| integer(&found[0])),
        "barrierWorkUnits": barrier.as_ref().and_then(|found| seconds(&found[2])),
        "statusLine": status.map(|found| found[0].trim().to_owned()).unwrap_or_default(),
        "logAvailable": !text.is_empty(),
        "log": if request.flag("includeLog") { text } else { "" },
    }))
}

/// Year filter on `column`, inlined because `year` is an integer.
fn year_filter(year: Option<i64>, column: &str) -> String {
    year.map_or_else(String::new, |year| format!(" AND {column} = {year}"))
}

/// Text of a JSON cell, treating null as empty.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `[PJ]` -> `PJ`, defaulting to `units`.
fn clean_unit(value: &Value) -> String {
    let unit = text(value).replace(['[', ']'], "");
    if unit.is_empty() {
        "units".to_owned()
    } else {
        unit
    }
}

/// Comma-separated SQL string literals.
fn sql_list<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    values.into_iter().map(sql_string).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A solved Tiny run stored as `<data>/runs/tiny/results.duckdb`.
    fn tiny_run(name: &str) -> Arc<AppState> {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/Tiny");
        let data = std::env::temp_dir().join(format!("tulipa-ui-results-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let run_dir = data.join("runs").join("tiny");
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::write(
            data.join("ui-settings.json"),
            json!({"runsDir": data.join("runs")}).to_string(),
        )
        .unwrap();
        let connection = Connection::open_in_memory().unwrap();
        tulipa_energy_model::io::read_csv_folder_inferred(&connection, &fixture).unwrap();
        let solver = tulipa_energy_model::solve_model::highs::HighsSolver {
            parameters: toml::Table::new(),
        };
        tulipa_energy_model::run_scenario::run_scenario(&connection, &solver, None, true).unwrap();
        let log = "Running HiGHS 1.11.0\nLP   has 120 rows; 96 cols; 300 nonzeros\nModel status        : Optimal\n";
        connection
            .execute_batch(&format!(
                "CREATE TABLE run_summary AS SELECT 'Tiny' AS scenario, 'HiGHS' AS solver, {} AS input_dir,
                        'OPTIMAL' AS termination_status, 1.0::DOUBLE AS objective, 10 AS model_variables;
                 CREATE TABLE timing_summary AS SELECT 0.5 AS load_sec, 1.5 AS solve_sec, 3.0 AS total_sec;
                 CREATE TABLE solver_settings AS SELECT 'threads' AS attribute, '2' AS value;
                 CREATE TABLE gurobi_log AS SELECT 'HiGHS' AS solver, {} AS log_text;
                 ATTACH {} AS results_out; COPY FROM DATABASE memory TO results_out; DETACH results_out;",
                sql_string(&fixture.display().to_string()),
                sql_string(log),
                sql_string(&run_dir.join("results.duckdb").display().to_string()),
            ))
            .unwrap();
        AppState::with_data_dir(data)
    }

    fn get(state: &Arc<AppState>, path: &str) -> Value {
        handle(state, &Request::new("GET", path, Vec::new()))
            .expect("result endpoint")
            .unwrap_or_else(|error| panic!("{path}: {error}"))
    }

    #[test]
    fn serves_results_of_a_tiny_run() {
        let state = tiny_run("tiny");
        let overview = get(&state, "/api/overview?run=tiny");
        assert_eq!(overview["years"], json!([2030]));
        assert_eq!(overview["summary"]["scenario"], "Tiny");
        assert_eq!(overview["hasSolution"], true);
        assert_eq!(overview["multiYear"], false);
        assert!(overview["costs"].as_array().unwrap().iter().any(|row| row["name"] == "assets_investment_cost"));
        assert!(!overview["investments"].as_array().unwrap().is_empty());
        let hub = overview["hubs"][0].as_str().expect("a consumer hub").to_owned();

        let dispatch = get(&state, &format!("/api/dispatch?run=tiny&hub={hub}&year=2030&repPeriod=1"));
        let rows = dispatch["rows"].as_array().unwrap();
        assert!(rows.iter().any(|row| row["direction"] == "supply"));
        assert!(rows.iter().all(|row| row["rep_period"] == 1));

        let balance = get(&state, &format!("/api/activity-balance?run=tiny&activity={hub}"));
        assert!(balance["rows"].as_array().unwrap().iter().all(|row| row["direction"] == "in"));
        assert!(balance["activities"].as_array().unwrap().iter().any(|row| row["asset"] == hub.as_str()));

        let metadata = get(&state, "/api/metadata?run=tiny");
        assert!(!metadata["technologies"].as_array().unwrap().is_empty());

        let stats = get(&state, "/api/solver-stats?run=tiny");
        assert_eq!(stats["matrix"]["original"], json!({"rows": 120, "columns": 96, "nonzeros": 300}));
        assert_eq!(stats["statusLine"], "Optimal");
        assert_eq!(stats["timing"]["solverOther"], 1.5);
        assert_eq!(stats["log"], "");
        assert!(get(&state, "/api/solver-stats?run=tiny&includeLog=true")["log"]
            .as_str()
            .unwrap()
            .contains("HiGHS"));

        let network = get(&state, "/api/network?run=tiny&year=2030&commodity=Electricity");
        assert_eq!(network["regional"], false);
        assert_eq!(network["links"][0]["placeholder"], true);

        let options = get(&state, "/api/flexibility/options?run=tiny");
        assert_eq!(options["technologies"][0]["technology"], "__total_power_load__");
        let flexibility = get(&state, "/api/flexibility?run=tiny&technology=__total_power_load__&node=__all__&hours=48");
        assert_eq!(flexibility["endHour"], 48);
        assert!(flexibility["rows"].as_array().unwrap().iter().any(|row| row["value"].as_f64().unwrap() > 0.0));
        assert!(!flexibility["prices"].as_array().unwrap().is_empty());

        let emissions = get(&state, "/api/emissions?run=tiny");
        assert_eq!(emissions["available"], false);
        assert!(handle(&state, &Request::new("GET", "/api/runs", Vec::new())).is_none());
        let _ = std::fs::remove_dir_all(state.runs_dir().parent().unwrap());
    }
}
