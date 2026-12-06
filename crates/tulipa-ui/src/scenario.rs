//! Scenario Space: a catalog of input parameters that can be varied, sampling
//! designs over them, and campaigns that run the model once per sampled variant.

mod campaign;
mod sampling;
mod sensitivity;

use std::sync::Arc;

use duckdb::ToSql;
use serde_json::{json, Map, Value};

use crate::api::Request;
use crate::datasets::{self, InputData};
use crate::state::AppState;
use crate::util::{query_rows, sql_ident, sql_string, ApiError, ApiResult};
use sampling::{Method, Range};

const DEFAULT_SEED: f64 = 20_260_821.0;

/// Input files whose numeric columns can be varied:
/// (family, file, entity kind, year column, key columns).
const PARAMETER_TABLES: &[(&str, &str, &str, &str, &[&str])] = &[
    ("Asset properties", "asset.csv", "asset", "", &["asset"]),
    ("Asset costs and limits", "asset-commission.csv", "asset", "commission_year", &["asset"]),
    ("Asset milestone parameters", "asset-milestone.csv", "asset", "milestone_year", &["asset"]),
    ("Asset stock and vintages", "asset-both.csv", "asset", "milestone_year", &["asset", "commission_year"]),
    ("Flow properties", "flow.csv", "flow", "", &["from_asset", "to_asset"]),
    ("Flow costs and efficiencies", "flow-commission.csv", "flow", "commission_year", &["from_asset", "to_asset"]),
    ("Flow operating parameters", "flow-milestone.csv", "flow", "milestone_year", &["from_asset", "to_asset"]),
    ("Transport stock and vintages", "flow-both.csv", "flow", "milestone_year", &["from_asset", "to_asset", "commission_year"]),
    ("Annual activity constraints", "annual-activity-balances.csv", "activity", "milestone_year", &["asset"]),
    ("Resource ceilings", "resource-ceilings.csv", "carrier", "milestone_year", &["carrier", "from_asset", "to_asset"]),
    ("Flow relationships", "flows-relationships.csv", "relationship", "milestone_year", &[]),
    ("Investment groups", "investment-group-asset.csv", "investment_group", "milestone_year", &["name"]),
    ("CHP flexibility", "iesa-chp-flows.csv", "technology", "milestone_year", &["technology"]),
    ("EV flexibility", "iesa-ev-flows.csv", "technology", "milestone_year", &["technology"]),
    ("Demand shifting", "iesa-shifting-flows.csv", "technology", "milestone_year", &["technology"]),
    ("Industrial shedding", "iesa-shedding-flows.csv", "technology", "milestone_year", &["technology"]),
    ("Storage windows", "iesa-storage-windows.csv", "technology", "milestone_year", &["technology"]),
];

const TECHNOLOGY_METADATA: &str = "metadata/technology-assets";
const ACTIVITY_METADATA: &str = "metadata/activity-assets";
const TECHNOLOGY_GROUPS: &[&str] = &["archetype", "sector", "subsector", "flexibility_type", "process_type", "tulipa_type"];
const ACTIVITY_GROUPS: &[&str] = &["node", "activity_type", "emission_target_bin"];
const ARCHETYPES: &[&str] = &["Wind", "Solar", "Battery", "Nuclear"];

pub fn handle(state: &Arc<AppState>, request: &Request) -> Option<ApiResult> {
    let method = request.method.as_str();
    Some(match (method, request.path.as_str()) {
        ("GET", "/api/scenario/catalog") => request.required("dataset").and_then(|dataset| catalog(state, dataset)),
        ("GET", "/api/scenario/entities") => entities(state, request),
        ("POST", "/api/scenario/validate") => request.json().and_then(|config| Ok(validate(state, &config)?.to_json())),
        ("POST", "/api/scenario/preview") => request.json().and_then(|config| preview(state, &config)),
        ("GET", "/api/campaigns") => campaign::list(state),
        ("POST", "/api/campaigns") => request.json().and_then(|config| campaign::create(state, config)),
        (_, path) => {
            let rest = path.strip_prefix("/api/campaigns/")?;
            match (method, rest.split_once('/')) {
                ("GET", None) => campaign::snapshot(state, rest),
                ("GET", Some((id, "sensitivity"))) => campaign::sensitivity(state, id),
                ("POST", Some((id, action @ ("cancel" | "pause" | "resume")))) => campaign::control(state, id, action),
                _ => return None,
            }
        }
    })
}

fn open_input(state: &AppState, dataset: &str) -> ApiResult<InputData> {
    InputData::open(&datasets::find(state, dataset)?.path)
}

/// One parameter that can be varied: a numeric column of an input file, or a run setting.
#[derive(Clone, Debug)]
struct Field {
    id: String,
    family: String,
    label: String,
    file: String,
    column: String,
    entity_kind: String,
    year_column: String,
    default_type: &'static str,
}

impl Field {
    fn view(&self) -> &str {
        self.file.trim_end_matches(".csv")
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "family": self.family, "label": self.label, "file": self.file,
            "column": self.column, "entityKind": self.entity_kind,
            "yearColumn": self.year_column, "defaultType": self.default_type,
        })
    }
}

fn field_label(column: &str) -> String {
    let text = column.replace('_', " ");
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn fields(input: &InputData) -> ApiResult<Vec<Field>> {
    let mut fields = Vec::new();
    // Temporal settings only matter when the model clusters chronological profiles.
    if datasets::summary(&input.root).clusterable {
        for (column, label) in [("representative_periods", "Representative days"), ("extreme_periods", "Forced extreme periods")] {
            fields.push(Field {
                id: format!("run|{column}"),
                family: "Temporal settings".into(),
                label: label.into(),
                file: String::new(),
                column: column.into(),
                entity_kind: "run".into(),
                year_column: String::new(),
                default_type: "set",
            });
        }
    }
    for &(family, file, kind, year_column, keys) in PARAMETER_TABLES {
        let view = file.trim_end_matches(".csv");
        let Some(table) = input.table(view) else { continue };
        for column in query_rows(input.connection(), &format!("DESCRIBE SELECT * FROM {table}"), &[])? {
            let name = column["column_name"].as_str().unwrap_or_default();
            let data_type = column["column_type"].as_str().unwrap_or_default().to_ascii_uppercase();
            let numeric = ["INT", "DOUBLE", "FLOAT", "DECIMAL"].iter().any(|token| data_type.contains(token));
            if numeric && !keys.contains(&name) && name != year_column {
                fields.push(Field {
                    id: format!("{file}|{name}"),
                    family: family.into(),
                    label: field_label(name),
                    file: file.into(),
                    column: name.into(),
                    entity_kind: kind.into(),
                    year_column: year_column.into(),
                    default_type: "multiply",
                });
            }
        }
    }
    Ok(fields)
}

fn find_field<'a>(fields: &'a [Field], id: &str) -> Option<&'a Field> {
    fields.iter().find(|field| field.id == id)
}

fn strings(input: &InputData, sql: &str, params: &[&dyn ToSql]) -> ApiResult<Vec<String>> {
    let mut statement = input.connection().prepare(sql)?;
    let values = statement.query_map(params, |row| row.get::<_, String>(0))?.collect::<Result<_, _>>()?;
    Ok(values)
}

fn archetype_condition(archetype: &str) -> &'static str {
    match archetype {
        "Wind" => "lower(sector) = 'power nl' AND lower(display_name) LIKE '%wind%'",
        "Solar" => "lower(sector) = 'power nl' AND lower(display_name) LIKE 'solar pv%'",
        "Battery" => "lower(sector) = 'power nl' AND lower(display_name) LIKE 'battery storage%'",
        "Nuclear" => "lower(sector) = 'power nl' AND lower(display_name) LIKE 'nuclear%'",
        _ => "FALSE",
    }
}

/// Example rows: capital cost of a few investable assets (IESA archetypes
/// when technology metadata is available) and the national CO2 target.
fn default_rows(input: &InputData) -> ApiResult<Vec<Value>> {
    let mut rows = Vec::new();
    let Some(commission) = input.table("asset-commission") else { return Ok(rows) };
    if !input.columns("asset-commission").iter().any(|column| column == "investment_cost") {
        return Ok(rows);
    }
    let year = strings(input, &format!("SELECT max(commission_year)::VARCHAR FROM {commission}"), &[])?
        .pop()
        .unwrap_or_default();
    let mut assets: Vec<(String, String, String)> = Vec::new();
    if let Some(technology) = input.table(TECHNOLOGY_METADATA) {
        for archetype in ARCHETYPES {
            let found = query_rows(
                input.connection(),
                &format!(
                    "SELECT metadata.asset AS id, metadata.display_name AS name
                     FROM {technology} AS metadata
                     INNER JOIN (SELECT DISTINCT asset FROM {commission}) AS commission USING (asset)
                     WHERE {}
                     ORDER BY CASE WHEN metadata.technology LIKE 'CL1_%' THEN 0 ELSE 1 END, metadata.display_name, metadata.asset
                     LIMIT 1",
                    archetype_condition(archetype)
                ),
                &[],
            )?;
            if let Some(row) = found.first() {
                let text = |key: &str| row[key].as_str().unwrap_or_default().to_owned();
                assets.push((text("id"), text("name"), archetype.to_lowercase()));
            }
        }
    }
    if assets.is_empty() {
        assets = strings(
            input,
            &format!("SELECT DISTINCT asset FROM {commission} WHERE investment_cost > 0 ORDER BY asset LIMIT 3"),
            &[],
        )?
        .into_iter()
        .map(|asset| (asset.clone(), asset.clone(), asset))
        .collect();
    }
    for (id, name, group) in assets {
        rows.push(json!({
            "parameter": "asset-commission.csv|investment_cost", "scope": "single", "groupBy": "", "groupValue": "",
            "entity": id, "years": year, "type": "multiply", "min": 0.8, "max": 1.6, "step": 0.2,
            "sampleGroup": group, "subparameter": format!("{name} ({id}) capex, {year}"), "notes": "",
        }));
    }
    let target = "act__CO2_Air_NL_Target";
    if let Some(balances) = input.table("annual-activity-balances") {
        if !strings(input, &format!("SELECT asset FROM {balances} WHERE asset = ? LIMIT 1"), &[&target])?.is_empty() {
            rows.push(json!({
                "parameter": "annual-activity-balances.csv|annual_rhs", "scope": "single", "groupBy": "", "groupValue": "",
                "entity": target, "years": "2050", "type": "set", "min": -5.0, "max": 5.0, "step": 1.0,
                "sampleGroup": "total_emissions", "subparameter": "Total CO2 target, 2050", "notes": "",
            }));
        }
    }
    Ok(rows)
}

fn catalog(state: &AppState, dataset: &str) -> ApiResult {
    let input = open_input(state, dataset)?;
    let fields = fields(&input)?;
    let mut families: Vec<&str> = fields.iter().map(|field| field.family.as_str()).collect();
    families.sort_unstable();
    families.dedup();
    Ok(json!({
        "fields": fields.iter().map(Field::to_json).collect::<Vec<_>>(),
        "families": families,
        "defaults": default_rows(&input)?,
        "maxSamples": sampling::MAX_SAMPLES as u64,
    }))
}

fn entities(state: &AppState, request: &Request) -> ApiResult {
    let input = open_input(state, request.required("dataset")?)?;
    let fields = fields(&input)?;
    let parameter = request.required("parameter")?;
    let field = find_field(&fields, parameter).ok_or_else(|| ApiError::bad_request(format!("Unknown model parameter: {parameter}")))?;
    let group_by = request.param("groupBy").unwrap_or("");
    let scope = request.param("scope").unwrap_or("single");
    let rows = |sql: String| query_rows(input.connection(), &sql, &[]);
    let file = input.table(field.view());
    let years: Vec<Value> = match &file {
        Some(file) if !field.year_column.is_empty() => {
            let year = sql_ident(&field.year_column);
            rows(format!("SELECT DISTINCT {year} AS value FROM {file} WHERE {year} IS NOT NULL ORDER BY value"))?
                .into_iter()
                .map(|row| row["value"].clone())
                .collect()
        }
        _ => Vec::new(),
    };
    let technology = input.table(TECHNOLOGY_METADATA);
    let activity = input.table(ACTIVITY_METADATA);
    let kind = field.entity_kind.as_str();
    let file_has = |column: &str| input.columns(field.view()).iter().any(|name| name == column);
    let mut groups = Vec::new();
    let (entities, group_fields): (Vec<Value>, &[&str]) = match (kind, &technology, &activity, &file) {
        ("run", ..) => (Vec::new(), &[]),
        ("asset" | "technology", Some(technology), ..) => {
            let entities = match (&activity, input.table("asset")) {
                (Some(activity), Some(assets)) if kind == "asset" => rows(format!(
                    "SELECT assets.asset AS id, coalesce(technology.display_name, activity.activity, assets.asset) AS name
                     FROM {assets} AS assets
                     LEFT JOIN {technology} AS technology USING (asset)
                     LEFT JOIN {activity} AS activity USING (asset)
                     ORDER BY name, id"
                ))?,
                _ => rows(format!(
                    "SELECT asset AS id, display_name AS name, sector, subsector, flexibility_type, process_type, tulipa_type
                     FROM {technology} ORDER BY display_name, technology"
                ))?,
            };
            if group_by == "archetype" {
                groups = ARCHETYPES.iter().map(|value| json!({ "id": value, "name": value })).collect();
            } else if TECHNOLOGY_GROUPS.contains(&group_by) {
                let column = sql_ident(group_by);
                groups = rows(format!("SELECT DISTINCT {column} AS id, {column} AS name FROM {technology} WHERE {column} IS NOT NULL ORDER BY id"))?;
            }
            (if scope == "single" { entities } else { Vec::new() }, TECHNOLOGY_GROUPS)
        }
        ("asset", None, ..) if input.has("asset") => {
            let typed = input.columns("asset").iter().any(|column| column == "type");
            if typed && group_by == "type" {
                groups = rows("SELECT DISTINCT type AS id, type AS name FROM \"asset\" WHERE type IS NOT NULL ORDER BY id".into())?;
            }
            let kind_column = if typed { ", type" } else { "" };
            (rows(format!("SELECT asset AS id, asset AS name{kind_column} FROM \"asset\" ORDER BY asset"))?, if typed { &["type"] } else { &[] })
        }
        ("activity", _, Some(activity), _) => {
            if ACTIVITY_GROUPS.contains(&group_by) {
                let column = sql_ident(group_by);
                groups = rows(format!("SELECT DISTINCT {column} AS id, {column}::VARCHAR AS name FROM {activity} ORDER BY id"))?;
            }
            let entities = rows(format!("SELECT asset AS id, activity AS name, node, activity_type, emission_target_bin FROM {activity} ORDER BY activity"))?;
            (entities, ACTIVITY_GROUPS)
        }
        ("flow", ..) if input.has("flow") => {
            if group_by == "carrier" {
                groups = rows("SELECT DISTINCT carrier AS id, carrier AS name FROM \"flow\" ORDER BY carrier".into())?;
            }
            let entities = rows(
                "SELECT from_asset || '|||' || to_asset AS id, from_asset || ' → ' || to_asset AS name, carrier
                 FROM \"flow\" ORDER BY carrier, from_asset, to_asset"
                    .into(),
            )?;
            (entities, &["carrier"])
        }
        ("carrier", .., Some(file)) => (rows(format!("SELECT DISTINCT carrier AS id, carrier AS name FROM {file} ORDER BY carrier"))?, &[]),
        ("relationship", .., Some(file)) => (
            rows(format!(
                "SELECT flow_1_from_asset || '|||' || flow_1_to_asset || '|||' || flow_2_from_asset || '|||' || flow_2_to_asset AS id,
                        flow_1_from_asset || ' → ' || flow_1_to_asset || ' / ' || flow_2_from_asset || ' → ' || flow_2_to_asset AS name
                 FROM {file} ORDER BY name"
            ))?,
            &[],
        ),
        ("investment_group", .., Some(file)) => (rows(format!("SELECT DISTINCT name AS id, name FROM {file} ORDER BY name"))?, &[]),
        // Without metadata, list the identifiers that appear in the file itself.
        (_, .., Some(file)) if file_has(entity_key(kind)) => {
            let key = sql_ident(entity_key(kind));
            (rows(format!("SELECT DISTINCT {key} AS id, {key} AS name FROM {file} ORDER BY id"))?, &[])
        }
        _ => (Vec::new(), &[]),
    };
    Ok(json!({ "entities": entities, "groups": groups, "groupFields": group_fields, "years": years }))
}

fn entity_key(kind: &str) -> &'static str {
    if kind == "technology" { "technology" } else { "asset" }
}

/// Identifiers selected by a metadata group (`groupBy = groupValue`).
fn group_ids(input: &InputData, kind: &str, group_by: &str, value: &str) -> ApiResult<Vec<String>> {
    if let (true, Some(technology)) = (matches!(kind, "asset" | "technology"), input.table(TECHNOLOGY_METADATA)) {
        let key = entity_key(kind);
        return if group_by == "archetype" {
            strings(input, &format!("SELECT {key} FROM {technology} WHERE {}", archetype_condition(value)), &[])
        } else if TECHNOLOGY_GROUPS.contains(&group_by) {
            strings(input, &format!("SELECT {key} FROM {technology} WHERE {}::VARCHAR = ?", sql_ident(group_by)), &[&value])
        } else {
            Ok(Vec::new())
        };
    }
    match (kind, group_by) {
        ("asset", "type") if input.has("asset") => strings(input, "SELECT asset FROM \"asset\" WHERE type = ?", &[&value]),
        ("activity", _) if ACTIVITY_GROUPS.contains(&group_by) => match input.table(ACTIVITY_METADATA) {
            Some(activity) => strings(input, &format!("SELECT asset FROM {activity} WHERE {}::VARCHAR = ?", sql_ident(group_by)), &[&value]),
            None => Ok(Vec::new()),
        },
        ("flow", "carrier") if input.has("flow") => {
            strings(input, "SELECT from_asset || '|||' || to_asset FROM \"flow\" WHERE carrier = ?", &[&value])
        }
        _ => Ok(Vec::new()),
    }
}

/// A validated parameter-space row.
#[derive(Clone, Debug)]
struct Row {
    parameter: String,
    label: String,
    family: String,
    file: String,
    column: String,
    entity_kind: String,
    year_column: String,
    operation: String,
    scope: String,
    entity: String,
    group_by: String,
    group_value: String,
    years: String,
    sample_group: String,
    subparameter: String,
    notes: String,
    min: f64,
    max: f64,
    step: f64,
}

impl Row {
    fn to_json(&self) -> Value {
        json!({
            "parameter": self.parameter, "label": self.label, "family": self.family,
            "file": self.file, "column": self.column, "entityKind": self.entity_kind,
            "yearColumn": self.year_column, "type": self.operation, "scope": self.scope,
            "entity": self.entity, "groupBy": self.group_by, "groupValue": self.group_value,
            "years": self.years, "sampleGroup": self.sample_group, "subparameter": self.subparameter,
            "min": self.min, "max": self.max, "step": self.step, "notes": self.notes,
        })
    }

    /// SQL filter selecting the input rows this parameter changes.
    fn condition(&self, input: &InputData) -> ApiResult<String> {
        let mut clauses = Vec::new();
        let identifiers = match self.scope.as_str() {
            "group" => group_ids(input, &self.entity_kind, &self.group_by, &self.group_value)?,
            "single" => vec![self.entity.clone()],
            _ => Vec::new(),
        };
        if self.scope != "all" {
            if identifiers.is_empty() {
                return Err(ApiError::bad_request(format!("No rows match {}", self.subparameter)));
            }
            let parts = |identifier: &String| identifier.split("|||").map(sql_string).collect::<Vec<_>>();
            let list = || identifiers.iter().map(|id| sql_string(id)).collect::<Vec<_>>().join(",");
            let matching = |columns: &[&str]| {
                let alternatives: Vec<String> = identifiers
                    .iter()
                    .map(|identifier| {
                        let values = parts(identifier);
                        let terms: Vec<String> = columns
                            .iter()
                            .zip(values.iter().chain(std::iter::repeat(&"NULL".to_owned())))
                            .map(|(column, value)| format!("{column} = {value}"))
                            .collect();
                        format!("({})", terms.join(" AND "))
                    })
                    .collect();
                format!("({})", alternatives.join(" OR "))
            };
            clauses.push(match self.entity_kind.as_str() {
                "flow" => matching(&["from_asset", "to_asset"]),
                "relationship" => matching(&["flow_1_from_asset", "flow_1_to_asset", "flow_2_from_asset", "flow_2_to_asset"]),
                "technology" => format!("technology IN ({})", list()),
                "carrier" => format!("carrier IN ({})", list()),
                "investment_group" => format!("name IN ({})", list()),
                _ => format!("asset IN ({})", list()),
            });
        }
        let years: Vec<&str> = self.years.split(',').map(str::trim).filter(|year| !year.is_empty()).collect();
        if !years.is_empty() && !self.year_column.is_empty() {
            let years = years
                .iter()
                .map(|year| year.parse::<i64>().map(|year| year.to_string()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| ApiError::bad_request("Years must be comma-separated integers"))?;
            clauses.push(format!("{} IN ({})", sql_ident(&self.year_column), years.join(",")));
        }
        Ok(clauses.join(" AND "))
    }
}

fn number(value: Option<&Value>) -> f64 {
    value
        .and_then(|value| value.as_f64().or_else(|| value.as_str()?.trim().parse().ok()))
        .unwrap_or(f64::NAN)
}

fn text(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// A checked campaign design, as returned by `/api/scenario/validate`.
struct Validation {
    rows: Vec<Row>,
    errors: Vec<String>,
    warnings: Vec<String>,
    method: Option<Method>,
    n: usize,
    seed: u64,
    keys: Vec<String>,
    ranges: Vec<Range>,
    implied: u128,
    formula: String,
}

impl Validation {
    fn valid(&self) -> bool {
        self.errors.is_empty()
    }

    fn dimensions(&self) -> Vec<Value> {
        self.keys
            .iter()
            .zip(&self.ranges)
            .map(|(key, range)| json!({ "key": key, "label": range.label, "min": range.min, "max": range.max, "step": range.step }))
            .collect()
    }

    fn to_json(&self) -> Value {
        json!({
            "valid": self.valid(),
            "canRun": self.valid() && self.implied <= sampling::MAX_SAMPLES,
            "errors": self.errors,
            "warnings": self.warnings,
            "impliedSampleSize": u64::try_from(self.implied).unwrap_or(u64::MAX),
            "sampleFormula": self.formula,
            "dimensions": self.dimensions(),
            "parameters": self.rows.iter().map(Row::to_json).collect::<Vec<_>>(),
        })
    }

    fn sample(&self) -> ApiResult<Vec<Vec<f64>>> {
        let method = self.method.ok_or_else(|| ApiError::bad_request("Unknown sampling method"))?;
        Ok(sampling::sample(method, &self.ranges, self.n, self.seed)?)
    }
}

fn parse_rows(fields: &[Field], config: &Value) -> (Vec<Row>, Vec<String>) {
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    let raw_rows = config["parameters"].as_array().cloned().unwrap_or_default();
    for (position, raw) in raw_rows.iter().enumerate() {
        let index = position + 1;
        if raw.get("enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(field) = find_field(fields, &text(raw, "parameter")) else {
            errors.push(format!("Row {index} has an unknown parameter"));
            continue;
        };
        let (min, max, step) = (number(raw.get("min")), number(raw.get("max")), number(raw.get("step")));
        if !(min.is_finite() && max.is_finite()) {
            errors.push(format!("Row {index} requires numeric Min and Max"));
            continue;
        }
        if min > max {
            errors.push(format!("Row {index} Min must not exceed Max"));
            continue;
        }
        let scope = Some(text(raw, "scope")).filter(|s| !s.is_empty()).unwrap_or_else(|| "all".into());
        if !matches!(scope.as_str(), "all" | "single" | "group") {
            errors.push(format!("Row {index} has an invalid scope"));
        }
        if scope == "single" && text(raw, "entity").is_empty() {
            errors.push(format!("Row {index} requires an asset, flow, activity, or group member"));
        }
        if scope == "group" && text(raw, "groupValue").is_empty() {
            errors.push(format!("Row {index} requires a metadata group value"));
        }
        let operation = Some(text(raw, "type")).filter(|s| !s.is_empty()).unwrap_or_else(|| field.default_type.into());
        if !matches!(operation.as_str(), "set" | "multiply") {
            errors.push(format!("Row {index} operation must be set or multiply"));
        }
        let sample_group = Some(text(raw, "sampleGroup").trim().to_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("row_{index}"));
        rows.push(Row {
            parameter: field.id.clone(),
            label: field.label.clone(),
            family: field.family.clone(),
            file: field.file.clone(),
            column: field.column.clone(),
            entity_kind: field.entity_kind.clone(),
            year_column: field.year_column.clone(),
            operation,
            scope,
            entity: text(raw, "entity"),
            group_by: text(raw, "groupBy"),
            group_value: text(raw, "groupValue"),
            years: text(raw, "years"),
            sample_group,
            subparameter: text(raw, "subparameter"),
            notes: text(raw, "notes"),
            min,
            max,
            step,
        });
    }
    if rows.is_empty() {
        errors.push("Select at least one parameter".into());
    }
    (rows, errors)
}

/// Sampled dimensions: rows sharing a sample group share one sampled value.
fn dimensions(rows: &[Row], errors: &mut Vec<String>) -> (Vec<String>, Vec<Range>) {
    let mut keys: Vec<String> = Vec::new();
    let mut ranges = Vec::new();
    for row in rows {
        if keys.contains(&row.sample_group) {
            continue;
        }
        let members: Vec<&Row> = rows.iter().filter(|other| other.sample_group == row.sample_group).collect();
        let signature = |r: &Row| [r.min.to_bits(), r.max.to_bits(), r.step.to_bits()];
        if members.iter().any(|member| signature(member) != signature(row)) {
            errors.push(format!("Grouped rows '{}' must use the same Min, Max, and Step", row.sample_group));
        }
        let mut labels: Vec<&str> = Vec::new();
        for member in &members {
            if !member.subparameter.is_empty() && !labels.contains(&member.subparameter.as_str()) {
                labels.push(&member.subparameter);
            }
        }
        keys.push(row.sample_group.clone());
        ranges.push(Range {
            label: if labels.is_empty() { row.label.clone() } else { labels.join(" + ") },
            min: row.min,
            max: row.max,
            step: row.step,
        });
    }
    (keys, ranges)
}

fn validate(state: &AppState, config: &Value) -> ApiResult<Validation> {
    let input = open_input(state, &text(config, "dataset"))?;
    let (rows, mut errors) = parse_rows(&fields(&input)?, config);
    let method_name = config.get("samplingMethod").and_then(Value::as_str).unwrap_or("lhs");
    let method = Method::parse(method_name);
    if method.is_none() {
        errors.push("Unknown sampling method".into());
    }
    let n = config.get("nVariants").map_or(16.0, |value| number(Some(value)));
    let n = if n.is_finite() { n.round().clamp(1.0, 100_000.0) as usize } else { 16 };
    let seed = config.get("seed").map_or(DEFAULT_SEED, |value| number(Some(value)));
    let seed = if seed.is_finite() { seed as i64 as u64 } else { DEFAULT_SEED as u64 };
    let (keys, ranges) = dimensions(&rows, &mut errors);
    if method == Some(Method::Sobol) && keys.len() > sampling::SOBOL_MAX_PARAMETERS {
        errors.push(format!("Sobol sampling supports at most {} sample groups", sampling::SOBOL_MAX_PARAMETERS));
    }
    let (mut implied, mut formula) = (0, String::new());
    if let (true, Some(method)) = (errors.is_empty(), method) {
        match sampling::size(method, &ranges, n) {
            Ok(size) => (implied, formula) = size,
            Err(error) => errors.push(error),
        }
    }
    if implied > sampling::MAX_SAMPLES {
        errors.push(format!("Campaign requires {implied} model runs. Reduce the design below 100,000 before running."));
    }
    let mut warnings = Vec::new();
    if method == Some(Method::Sobol) && !n.is_power_of_two() {
        warnings.push("Sobol base sample N is usually chosen as a power of two.".to_owned());
    }
    Ok(Validation { rows, errors, warnings, method, n, seed, keys, ranges, implied, formula })
}

fn preview(state: &AppState, config: &Value) -> ApiResult {
    let validation = validate(state, config)?;
    let mut payload = validation.to_json();
    if !validation.valid() {
        payload["rows"] = json!([]);
        return Ok(payload);
    }
    let rows: Vec<Value> = validation
        .sample()?
        .iter()
        .take(20)
        .enumerate()
        .map(|(index, values)| {
            let mut row: Map<String, Value> = validation.keys.iter().cloned().zip(values.iter().map(|v| json!(v))).collect();
            row.insert("variant".into(), json!(index + 1));
            Value::Object(row)
        })
        .collect();
    payload["shown"] = json!(rows.len());
    payload["rows"] = json!(rows);
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    pub(super) fn tiny() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/Tiny").canonicalize().unwrap()
    }

    pub(super) fn tiny_config(method: &str) -> Value {
        json!({
            "dataset": tiny().display().to_string(),
            "samplingMethod": method, "nVariants": 3, "seed": 11, "workers": 1,
            "temporalMode": "input", "solver": "highs", "solveMethod": "automatic", "threads": 1,
            "outputPrefix": "test campaign",
            "parameters": [
                { "parameter": "asset-commission.csv|investment_cost", "scope": "single", "entity": "wind", "years": "2030",
                  "type": "multiply", "min": 0.5, "max": 1.5, "step": 0.5, "sampleGroup": "wind capex", "subparameter": "Wind capex" },
                { "parameter": "asset-commission.csv|investment_cost", "scope": "single", "entity": "solar", "years": "2030",
                  "type": "multiply", "min": 0.5, "max": 1.5, "step": 0.5, "sampleGroup": "wind capex", "subparameter": "Solar capex" },
                { "parameter": "flow-milestone.csv|operational_cost", "scope": "all", "years": "",
                  "type": "set", "min": 0.01, "max": 0.02, "step": 0.01, "sampleGroup": "" },
            ],
        })
    }

    /// A scratch folder removed when dropped.
    pub(super) struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Self(std::env::temp_dir().join(format!("tulipa-ui-{name}-{}-{unique}", std::process::id())))
        }

        pub fn state(&self) -> Arc<AppState> {
            AppState::with_data_dir(self.0.join("data"))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn catalog_lists_generic_parameters_and_defaults() {
        let scratch = Scratch::new("catalog");
        let payload = catalog(&scratch.state(), &tiny().display().to_string()).unwrap();
        let ids: Vec<&str> = payload["fields"].as_array().unwrap().iter().filter_map(|f| f["id"].as_str()).collect();
        assert!(ids.contains(&"asset-commission.csv|investment_cost"));
        assert!(ids.contains(&"asset.csv|capacity"));
        assert!(!ids.iter().any(|id| id.ends_with("|commission_year") || id.ends_with("|investable") || id.starts_with("run|")));
        let defaults = payload["defaults"].as_array().unwrap();
        assert_eq!(defaults.iter().map(|row| row["entity"].as_str().unwrap()).collect::<Vec<_>>(), ["ccgt", "ocgt", "solar"]);
        assert_eq!(defaults[0]["years"], "2030");
    }

    #[test]
    fn entities_fall_back_to_input_files() {
        let scratch = Scratch::new("entities");
        let state = scratch.state();
        let dataset = tiny().display().to_string();
        let query = |parameter: &str, group_by: &str| {
            let path = format!("/api/scenario/entities?dataset={dataset}&parameter={parameter}&groupBy={group_by}");
            entities(&state, &Request::new("GET", &path.replace('|', "%7C"), Vec::new())).unwrap()
        };
        let assets = query("asset-commission.csv|investment_cost", "type");
        assert_eq!(assets["groupFields"], json!(["type"]));
        assert!(assets["groups"].as_array().unwrap().iter().any(|group| group["id"] == "producer"));
        assert_eq!(assets["years"], json!([2030]));
        let flows = query("flow-milestone.csv|operational_cost", "carrier");
        assert_eq!(flows["entities"][0]["id"], "ccgt|||demand");
        assert_eq!(flows["groups"], json!([{ "id": "electricity", "name": "electricity" }]));
    }

    #[test]
    fn validates_and_previews_designs() {
        let scratch = Scratch::new("validate");
        let state = scratch.state();
        let validation = validate(&state, &tiny_config("factorial")).unwrap().to_json();
        assert_eq!(validation["valid"], true, "{validation}");
        assert_eq!(validation["sampleFormula"], "3 × 2 = 6");
        assert_eq!(validation["dimensions"][0]["label"], "Wind capex + Solar capex");
        assert_eq!(validation["dimensions"][1]["key"], "row_3");

        let preview = preview(&state, &tiny_config("lhs")).unwrap();
        assert_eq!(preview["impliedSampleSize"], 3);
        assert_eq!(preview["rows"].as_array().unwrap().len(), 3);
        let first = &preview["rows"][0];
        assert_eq!(first["variant"], 1);
        assert!((0.5..=1.5).contains(&first["wind capex"].as_f64().unwrap()));

        let mut broken = tiny_config("sobol");
        broken["parameters"][1]["max"] = json!(2.0);
        broken["parameters"][2]["min"] = json!("x");
        let result = validate(&state, &broken).unwrap().to_json();
        assert_eq!(result["valid"], false);
        assert_eq!(result["errors"], json!(["Row 3 requires numeric Min and Max", "Grouped rows 'wind capex' must use the same Min, Max, and Step"]));
        assert_eq!(result["warnings"].as_array().unwrap().len(), 1);
    }
}
