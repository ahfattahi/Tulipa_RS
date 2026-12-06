//! Input review: inspect a dataset folder before it is run.
//!
//! The IESA-derived datasets ship `metadata/*` files describing technologies
//! and activities. Generic Tulipa datasets do not, so every section falls back
//! to what the asset and flow tables say.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use duckdb::Connection;
use serde_json::{json, Value};

use crate::api::Request;
use crate::datasets;
use crate::state::AppState;
use crate::util::{query_rows, sql_ident, sql_string, ApiError, ApiResult};

pub fn handle(state: &Arc<AppState>, request: &Request) -> Option<ApiResult> {
    let handler: fn(&Review, &Request) -> ApiResult = match request.path.as_str() {
        "/api/input-review" => Review::section,
        "/api/input-asset-graph" => Review::asset_graph,
        _ => return None,
    };
    Some(Review::open(state, request).and_then(|review| handler(&review, request)))
}

/// SQL source reading a dataset file by stem (`asset`, `flow-milestone`,
/// `metadata/technology-assets`). Metadata split per milestone year
/// (`metadata/<stem>-<year>.csv`) is read as one union when the combined file is absent.
pub(crate) fn scan(root: &Path, stem: &str, with_filename: bool) -> Option<String> {
    let options = if with_filename {
        ", union_by_name = true, filename = true"
    } else {
        ", union_by_name = true"
    };
    let source = |reader: &str, path: &Path| {
        let path = path.to_string_lossy().replace('\\', "/");
        format!("{reader}({}{options})", sql_string(&path))
    };
    for (extension, reader) in [("csv", "read_csv_auto"), ("parquet", "read_parquet")] {
        let path = root.join(format!("{stem}.{extension}"));
        if path.is_file() {
            return Some(source(reader, &path));
        }
    }
    let (folder, name) = stem.split_once('/')?;
    let folder = root.join(folder);
    let prefix = format!("{name}-");
    let split = std::fs::read_dir(&folder).ok()?.flatten().any(|entry| {
        let file = entry.file_name().to_string_lossy().into_owned();
        file.starts_with(&prefix) && file.ends_with(".csv")
    });
    split.then(|| source("read_csv_auto", &folder.join(format!("{prefix}*.csv"))))
}

pub(crate) fn relation_columns(connection: &Connection, source: &str) -> ApiResult<Vec<String>> {
    Ok(query_rows(connection, &format!("DESCRIBE SELECT * FROM {source} LIMIT 0"), &[])?
        .iter()
        .filter_map(|row| row["column_name"].as_str().map(str::to_owned))
        .collect())
}

/// `source` with missing `columns` added as typed defaults, or an empty
/// relation with those columns when the source is absent.
pub(crate) fn relation(
    connection: &Connection,
    source: Option<&str>,
    columns: &[(&str, &str)],
) -> ApiResult<String> {
    let Some(source) = source else {
        let fields: Vec<String> = columns
            .iter()
            .map(|(name, default)| format!("{default} AS {}", sql_ident(name)))
            .collect();
        return Ok(format!("(SELECT {} WHERE false)", fields.join(", ")));
    };
    let available = relation_columns(connection, source)?;
    let missing: String = columns
        .iter()
        .filter(|(name, _)| !available.iter().any(|column| column == name))
        .map(|(name, default)| format!(", {default} AS {}", sql_ident(name)))
        .collect();
    Ok(format!("(SELECT *{missing} FROM {source})"))
}

/// Region of an IESA regional asset (`tech__CL12_...` -> `CL12`).
pub(crate) fn cluster_region(asset: &str) -> Option<String> {
    let rest = asset
        .strip_prefix("tech__")
        .or_else(|| asset.strip_prefix("act__"))?;
    let digits = rest.strip_prefix("CL")?;
    let end = digits.find(|c: char| !c.is_ascii_digit())?;
    (end > 0 && digits[end..].starts_with('_')).then(|| format!("CL{}", &digits[..end]))
}

/// Technology and activity descriptions, one row per asset.
///
/// `technologies`: asset, id, name, sector, subsector, flexibility_type, units,
/// process_type, main_activity, profile_type, node.
/// `activities`: asset, name, units, activity_type, dispatch_type, node, label,
/// emission_target_bin.
/// Without metadata files, producers, conversions and storage count as
/// technologies and hubs and consumers as activities.
pub(crate) struct Catalog {
    pub technologies: String,
    pub activities: String,
    pub technology_source: Option<String>,
    pub activity_source: Option<String>,
}

const TECHNOLOGY_FIELDS: [(&str, &str); 9] = [
    ("id", "technology"),
    ("name", "display_name"),
    ("sector", "sector"),
    ("subsector", "subsector"),
    ("flexibility_type", "flexibility_type"),
    ("units", "units"),
    ("process_type", "process_type"),
    ("main_activity", "main_activity"),
    ("profile_type", "profile_type"),
];

const ACTIVITY_FIELDS: [(&str, &str); 6] = [
    ("name", "activity"),
    ("units", "units"),
    ("activity_type", "activity_type"),
    ("dispatch_type", "dispatch_type"),
    ("node", "node"),
    ("label", "label"),
];

fn grouped_metadata(
    connection: &Connection,
    source: &str,
    fields: &[(&str, &str)],
    extra: &[(&str, &str, &str, &str)],
) -> ApiResult<String> {
    let available = relation_columns(connection, source)?;
    let has = |column: &str| available.iter().any(|candidate| candidate == column);
    let mut select: Vec<String> = fields
        .iter()
        .map(|(alias, column)| match has(column) {
            true => format!("CAST(any_value({}) AS VARCHAR) AS {alias}", sql_ident(column)),
            false => format!("NULL::VARCHAR AS {alias}"),
        })
        .collect();
    select.extend(extra.iter().map(|(alias, column, expression, fallback)| {
        format!("{} AS {alias}", if has(column) { expression } else { fallback })
    }));
    Ok(format!("(SELECT asset, {} FROM {source} GROUP BY asset)", select.join(", ")))
}

pub(crate) fn catalog(connection: &Connection, root: Option<&Path>, asset: &str) -> ApiResult<Catalog> {
    let technology_source = root.and_then(|root| scan(root, "metadata/technology-assets", false));
    let activity_source = root.and_then(|root| scan(root, "metadata/activity-assets", false));
    let technologies = match &technology_source {
        Some(source) => grouped_metadata(
            connection,
            source,
            &TECHNOLOGY_FIELDS,
            &[(
                "node",
                "technology",
                "nullif(any_value(regexp_extract(technology, '^(CL[0-9]+)_', 1)), '')",
                "NULL::VARCHAR",
            )],
        )?,
        None => format!(
            "(SELECT asset, asset AS id, asset AS name, type AS sector, NULL::VARCHAR AS subsector,
                     CASE WHEN type = 'storage' THEN 'Storage' END AS flexibility_type, 'MW' AS units,
                     type AS process_type, NULL::VARCHAR AS main_activity, NULL::VARCHAR AS profile_type,
                     NULL::VARCHAR AS node
              FROM {asset} WHERE type IN ('producer', 'conversion', 'storage'))"
        ),
    };
    let activities = match &activity_source {
        Some(source) => grouped_metadata(
            connection,
            source,
            &ACTIVITY_FIELDS,
            &[(
                "emission_target_bin",
                "emission_target_bin",
                "coalesce(max(TRY_CAST(emission_target_bin AS INTEGER)), 0)",
                "0",
            )],
        )?,
        None => format!(
            "(SELECT asset, asset AS name, 'MWh' AS units, type AS activity_type, NULL::VARCHAR AS dispatch_type,
                     NULL::VARCHAR AS node, NULL::VARCHAR AS label, 0 AS emission_target_bin
              FROM {asset} WHERE type IN ('hub', 'consumer'))"
        ),
    };
    Ok(Catalog {
        technologies,
        activities,
        technology_source,
        activity_source,
    })
}

const ASSET_COLUMNS: [(&str, &str); 2] = [("asset", "NULL::VARCHAR"), ("type", "NULL::VARCHAR")];
const FLOW_COLUMNS: [(&str, &str); 4] = [
    ("from_asset", "NULL::VARCHAR"),
    ("to_asset", "NULL::VARCHAR"),
    ("carrier", "NULL::VARCHAR"),
    ("is_transport", "false"),
];

struct Review {
    connection: Connection,
    root: std::path::PathBuf,
    name: String,
    asset: String,
    flow: String,
    catalog: Catalog,
}

fn text(row: &Value, key: &str) -> String {
    row[key].as_str().unwrap_or_default().to_owned()
}

impl Review {
    fn open(state: &Arc<AppState>, request: &Request) -> ApiResult<Self> {
        let dataset = datasets::find(state, request.required("dataset")?)?;
        if !dataset.path.is_dir() {
            return Err(ApiError::bad_request(format!(
                "input folder not found: {}",
                dataset.path.display()
            )));
        }
        let connection = Connection::open_in_memory()?;
        let root = dataset.path;
        let asset = relation(&connection, scan(&root, "asset", false).as_deref(), &ASSET_COLUMNS)?;
        let flow = relation(&connection, scan(&root, "flow", false).as_deref(), &FLOW_COLUMNS)?;
        let catalog = catalog(&connection, Some(&root), &asset)?;
        Ok(Self {
            connection,
            root,
            name: dataset.name,
            asset,
            flow,
            catalog,
        })
    }

    fn rows(&self, sql: &str) -> ApiResult<Vec<Value>> {
        query_rows(&self.connection, sql, &[])
    }

    fn count(&self, sql: &str) -> ApiResult<i64> {
        Ok(self.connection.query_row(sql, [], |row| row.get(0))?)
    }

    fn table(&self, stem: &str, columns: &[(&str, &str)]) -> ApiResult<String> {
        relation(&self.connection, scan(&self.root, stem, false).as_deref(), columns)
    }

    fn section(&self, request: &Request) -> ApiResult {
        match request.param("section").unwrap_or("summary") {
            "summary" => self.summary(),
            "system-map" => self.system_map(),
            "technologies" => self.technologies(),
            "stoichiometry" => self.stoichiometry(request.param("technology")),
            "policies" => self.policies(),
            "regional" => self.regional(request.param("region")),
            other => Err(ApiError::bad_request(format!("unknown input review section: {other}"))),
        }
    }

    fn summary(&self) -> ApiResult {
        let Catalog { technologies, activities, .. } = &self.catalog;
        let (asset, flow) = (&self.asset, &self.flow);
        let assets_by_type = self.rows(&format!(
            "SELECT type AS \"group\", count(*) AS value FROM {asset} GROUP BY type ORDER BY value DESC, type"
        ))?;
        let sectors = self.rows(&format!(
            "SELECT sector AS \"group\", count(*) AS value FROM {technologies} GROUP BY sector ORDER BY value DESC, sector"
        ))?;
        let energy_filter = if self.catalog.activity_source.is_some() {
            "WHERE (from_asset IN (SELECT asset FROM energy) OR to_asset IN (SELECT asset FROM energy))
               AND lower(carrier) <> 'disposal'"
                .to_owned()
        } else {
            "WHERE carrier IS NOT NULL".to_owned()
        };
        let carriers = self.rows(&format!(
            "WITH energy AS (
                SELECT asset FROM {activities}
                WHERE activity_type IN ('Energy', 'Fix Energy')
                  AND regexp_matches(units, '(?i)(PJ|GJ|TWh|GWh|MWh|kWh|GW|MW|kW)')
             )
             SELECT carrier AS \"group\", count(*) AS value FROM {flow} {energy_filter}
             GROUP BY carrier ORDER BY value DESC, carrier"
        ))?;
        let mut years = Vec::new();
        for stem in ["timeframe-data", "rep-periods-data", "asset-milestone"] {
            if scan(&self.root, stem, false).is_none() {
                continue;
            }
            let source = self.table(stem, &[("milestone_year", "NULL::INTEGER")])?;
            years = self
                .rows(&format!(
                    "SELECT DISTINCT milestone_year AS year FROM {source} WHERE milestone_year IS NOT NULL ORDER BY year"
                ))?
                .into_iter()
                .map(|row| row["year"].clone())
                .collect();
            break;
        }
        let assets = self.rows(&format!(
            "WITH metadata AS (
                SELECT id, asset, name, sector, subsector FROM {technologies}
                UNION ALL BY NAME
                SELECT name AS id, asset, name, '' AS sector, activity_type AS subsector FROM {activities}
             ), connected AS (
                SELECT from_asset AS asset FROM {flow} UNION SELECT to_asset AS asset FROM {flow}
             )
             SELECT DISTINCT metadata.* FROM metadata JOIN connected USING (asset) ORDER BY name, id"
        ))?;
        let total_assets: i64 = assets_by_type.iter().filter_map(|row| row["value"].as_i64()).sum();
        Ok(json!({
            "summary": {
                "dataset": self.name,
                "assets": total_assets,
                "flows": self.count(&format!("SELECT count(*) FROM {flow}"))?,
                "technologies": self.count(&format!("SELECT count(DISTINCT asset) FROM {technologies}"))?,
                "activities": self.count(&format!("SELECT count(DISTINCT asset) FROM {activities}"))?,
                "years": years,
            },
            "assetsByType": assets_by_type,
            "sectors": sectors,
            "carriers": carriers,
            "assets": assets,
        }))
    }

    fn system_map(&self) -> ApiResult {
        let Catalog { technologies, activities, technology_source, activity_source } = &self.catalog;
        let mut nodes = self.rows(&format!("SELECT * FROM {} ORDER BY asset", self.asset))?;
        let flows = self.rows(&format!("SELECT * FROM {} ORDER BY from_asset, to_asset", self.flow))?;
        let mut details: HashMap<String, Vec<Value>> = HashMap::new();
        for (source, kind) in [(technology_source, "Technology"), (activity_source, "Activity")] {
            let Some(source) = source else { continue };
            for mut row in self.rows(&format!("SELECT DISTINCT * FROM {source}"))? {
                row["kind"] = json!(kind);
                details.entry(text(&row, "asset")).or_default().push(row);
            }
        }
        let mut info: HashMap<String, Value> = HashMap::new();
        let described = self.rows(&format!(
            "SELECT asset, name, sector, subsector, node, 'Technology' AS kind FROM {technologies}
             UNION ALL
             SELECT asset, name, activity_type, dispatch_type, node, 'Activity' FROM {activities}"
        ))?;
        for row in described {
            info.entry(text(&row, "asset")).or_insert(row);
        }
        for node in &mut nodes {
            let asset = text(node, "asset");
            let described = info.get(&asset).cloned().unwrap_or_else(|| json!({}));
            let field = |key: &str, default: &str| {
                described[key].as_str().filter(|value| !value.is_empty()).unwrap_or(default).to_owned()
            };
            let region = cluster_region(&asset).unwrap_or_else(|| field("node", "NL"));
            node["name"] = json!(field("name", &asset));
            node["kind"] = json!(field("kind", "Auxiliary"));
            node["sector"] = json!(field("sector", "Auxiliary"));
            node["subsector"] = json!(field("subsector", ""));
            node["region"] = json!(region);
            node["metadata"] = json!(details.remove(&asset).unwrap_or_default());
        }
        Ok(json!({ "nodes": nodes, "flows": flows }))
    }

    fn technologies(&self) -> ApiResult {
        let milestones = self.table("asset-milestone", &[("asset", "NULL::VARCHAR"), ("milestone_year", "NULL::INTEGER")])?;
        let Some(source) = scan(&self.root, "metadata/technology-assets", true) else {
            let commission = self.table(
                "asset-commission",
                &[
                    ("asset", "NULL::VARCHAR"),
                    ("commission_year", "NULL::INTEGER"),
                    ("investment_cost", "NULL::DOUBLE"),
                    ("fixed_cost", "NULL::DOUBLE"),
                ],
            )?;
            let flow_milestone = self.table(
                "flow-milestone",
                &[
                    ("from_asset", "NULL::VARCHAR"),
                    ("milestone_year", "NULL::INTEGER"),
                    ("operational_cost", "NULL::DOUBLE"),
                ],
            )?;
            let rows = self.rows(&format!(
                "WITH variable AS (
                    SELECT from_asset AS asset, milestone_year, max(operational_cost) AS variable_cost
                    FROM {flow_milestone} GROUP BY ALL
                 )
                 SELECT technology.id AS technology, technology.asset, technology.name, technology.sector,
                        technology.subsector, technology.process_type, technology.flexibility_type,
                        technology.main_activity, technology.units AS capacity_unit, 'MWh' AS activity_unit,
                        coalesce(commission.commission_year, (SELECT min(milestone_year) FROM {milestones})) AS year,
                        commission.investment_cost, commission.fixed_cost, variable.variable_cost
                 FROM {} AS technology
                 LEFT JOIN {commission} AS commission ON commission.asset = technology.asset
                 LEFT JOIN variable ON variable.asset = technology.asset AND variable.milestone_year = commission.commission_year
                 ORDER BY technology.sector, technology.name, year LIMIT 10000",
                self.catalog.technologies
            ))?;
            return Ok(json!({ "rows": rows }));
        };
        let metadata = relation(
            &self.connection,
            Some(&source),
            &[
                ("technology", "NULL::VARCHAR"),
                ("display_name", "NULL::VARCHAR"),
                ("sector", "NULL::VARCHAR"),
                ("subsector", "NULL::VARCHAR"),
                ("process_type", "NULL::VARCHAR"),
                ("flexibility_type", "NULL::VARCHAR"),
                ("main_activity", "NULL::VARCHAR"),
                ("units", "NULL::VARCHAR"),
                ("investment_cost", "NULL::DOUBLE"),
                ("fixed_cost", "NULL::DOUBLE"),
                ("variable_cost", "NULL::DOUBLE"),
            ],
        )?;
        let rows = self.rows(&format!(
            "WITH activity_units AS (
                SELECT name AS activity, any_value(units) AS units FROM {} GROUP BY name
             )
             SELECT DISTINCT metadata.technology, metadata.asset, metadata.display_name AS name,
                    metadata.sector, metadata.subsector, metadata.process_type, metadata.flexibility_type,
                    metadata.main_activity, metadata.units AS capacity_unit, activity_units.units AS activity_unit,
                    coalesce(TRY_CAST(regexp_extract(metadata.filename, '([0-9]{{4}})[.]csv', 1) AS INTEGER),
                             (SELECT min(milestone_year) FROM {milestones})) AS year,
                    metadata.investment_cost, metadata.fixed_cost, metadata.variable_cost
             FROM {metadata} AS metadata
             LEFT JOIN activity_units ON activity_units.activity = metadata.main_activity
             ORDER BY metadata.sector, metadata.display_name, year LIMIT 10000",
            self.catalog.activities
        ))?;
        Ok(json!({ "rows": rows }))
    }

    fn stoichiometry(&self, technology: Option<&str>) -> ApiResult {
        let Catalog { technologies, activities, .. } = &self.catalog;
        let options = self.rows(&format!(
            "SELECT id, any_value(name) AS name, any_value(sector) AS sector, any_value(subsector) AS subsector,
                    any_value(units) AS units, any_value(process_type) AS process_type,
                    any_value(flexibility_type) AS flexibility_type
             FROM {technologies} GROUP BY id ORDER BY name, id"
        ))?;
        let selected = technology
            .map(str::to_owned)
            .or_else(|| options.first().map(|row| text(row, "id")))
            .unwrap_or_default();
        let flow = &self.flow;
        let balance = match scan(&self.root, "metadata/balance-coefficients", false) {
            Some(source) => {
                let source = relation(
                    &self.connection,
                    Some(&source),
                    &[
                        ("technology", "NULL::VARCHAR"),
                        ("activity", "NULL::VARCHAR"),
                        ("carrier", "NULL::VARCHAR"),
                        ("coefficient", "NULL::DOUBLE"),
                        ("from_asset", "NULL::VARCHAR"),
                        ("to_asset", "NULL::VARCHAR"),
                    ],
                )?;
                format!(
                    "SELECT technology, activity, carrier, coefficient, from_asset, to_asset
                     FROM {source} WHERE technology = $1"
                )
            }
            // Without balance coefficients, a technology consumes its inputs and produces its outputs.
            None => format!(
                "SELECT $1 AS technology, from_asset AS activity, carrier, -1.0 AS coefficient, from_asset, to_asset
                 FROM {flow} WHERE to_asset IN (SELECT asset FROM {technologies} WHERE id = $1)
                 UNION ALL
                 SELECT $1, to_asset, carrier, 1.0, from_asset, to_asset
                 FROM {flow} WHERE from_asset IN (SELECT asset FROM {technologies} WHERE id = $1)"
            ),
        };
        let flow_details = relation(
            &self.connection,
            scan(&self.root, "flow", false).as_deref(),
            &[
                ("from_asset", "NULL::VARCHAR"),
                ("to_asset", "NULL::VARCHAR"),
                ("is_transport", "false"),
                ("capacity", "NULL::DOUBLE"),
                ("technical_lifetime", "NULL::DOUBLE"),
                ("economic_lifetime", "NULL::DOUBLE"),
                ("discount_rate", "NULL::DOUBLE"),
            ],
        )?;
        let milestone = self.table(
            "flow-milestone",
            &[
                ("from_asset", "NULL::VARCHAR"),
                ("to_asset", "NULL::VARCHAR"),
                ("milestone_year", "NULL::INTEGER"),
                ("investable", "NULL::BOOLEAN"),
                ("operational_cost", "NULL::DOUBLE"),
                ("commodity_price", "NULL::DOUBLE"),
            ],
        )?;
        let commission = self.table(
            "flow-commission",
            &[
                ("from_asset", "NULL::VARCHAR"),
                ("to_asset", "NULL::VARCHAR"),
                ("commission_year", "NULL::INTEGER"),
                ("fixed_cost", "NULL::DOUBLE"),
                ("investment_cost", "NULL::DOUBLE"),
                ("investment_limit", "NULL::DOUBLE"),
                ("capacity_coefficient", "NULL::DOUBLE"),
                ("conversion_coefficient", "NULL::DOUBLE"),
                ("producer_efficiency", "NULL::DOUBLE"),
            ],
        )?;
        let rows = query_rows(
            &self.connection,
            &format!(
                "WITH balance AS ({balance}), asset_names AS (
                    SELECT asset, any_value(name) AS name, any_value(units) AS units FROM (
                        SELECT asset, name, units FROM {technologies}
                        UNION ALL SELECT asset, name, units FROM {activities}
                    ) GROUP BY asset
                 )
                 SELECT balance.technology, balance.activity, balance.carrier, balance.coefficient,
                        balance.from_asset, balance.to_asset,
                        source.name AS from_name, source.units AS from_unit,
                        target.name AS to_name, target.units AS to_unit,
                        flow.is_transport, flow.capacity, flow.technical_lifetime, flow.economic_lifetime,
                        flow.discount_rate, milestone.milestone_year AS year, milestone.investable,
                        milestone.operational_cost, milestone.commodity_price,
                        commission.fixed_cost AS flow_fixed_cost, commission.investment_cost AS flow_investment_cost,
                        commission.investment_limit, commission.capacity_coefficient,
                        commission.conversion_coefficient, commission.producer_efficiency
                 FROM balance
                 LEFT JOIN asset_names AS source ON source.asset = balance.from_asset
                 LEFT JOIN asset_names AS target ON target.asset = balance.to_asset
                 LEFT JOIN {flow_details} AS flow
                    ON flow.from_asset = balance.from_asset AND flow.to_asset = balance.to_asset
                 LEFT JOIN {milestone} AS milestone
                    ON milestone.from_asset = balance.from_asset AND milestone.to_asset = balance.to_asset
                 LEFT JOIN {commission} AS commission
                    ON commission.from_asset = balance.from_asset AND commission.to_asset = balance.to_asset
                   AND (milestone.milestone_year IS NULL OR commission.commission_year IS NULL
                        OR commission.commission_year = milestone.milestone_year)
                 ORDER BY abs(balance.coefficient) DESC, balance.activity, year"
            ),
            &[&selected],
        )?;
        Ok(json!({ "technologies": options, "selected": selected, "rows": rows }))
    }

    fn policies(&self) -> ApiResult {
        let annual = self.table(
            "annual-activity-balances",
            &[
                ("asset", "NULL::VARCHAR"),
                ("milestone_year", "NULL::INTEGER"),
                ("balance_sense", "NULL::VARCHAR"),
                ("annual_rhs", "NULL::DOUBLE"),
            ],
        )?;
        let resources = self.table(
            "resource-ceilings",
            &[
                ("carrier", "NULL::VARCHAR"),
                ("milestone_year", "NULL::INTEGER"),
                ("ceiling", "NULL::DOUBLE"),
                ("coefficient", "NULL::DOUBLE"),
                ("from_asset", "NULL::VARCHAR"),
                ("to_asset", "NULL::VARCHAR"),
            ],
        )?;
        let groups = self.table(
            "investment-group-asset",
            &[
                ("name", "NULL::VARCHAR"),
                ("milestone_year", "NULL::INTEGER"),
                ("constraint_sense", "NULL::VARCHAR"),
                ("rhs", "NULL::DOUBLE"),
                ("invest_method", "NULL::VARCHAR"),
            ],
        )?;
        let regional_caps = match scan(&self.root, "regional-cap-groups", false) {
            Some(source) => self.rows(&format!("SELECT * FROM {source} ORDER BY 1"))?,
            None => Vec::new(),
        };
        Ok(json!({
            "annualTargets": self.rows(&format!(
                "SELECT asset, milestone_year AS year, balance_sense AS sense, annual_rhs AS rhs, 'Annual target' AS family
                 FROM {annual}
                 WHERE balance_sense <> '==' AND (balance_sense = '<=' OR abs(annual_rhs) > 1e-12)
                 ORDER BY milestone_year, asset"
            ))?,
            "resourceCeilings": self.rows(&format!(
                "SELECT carrier, milestone_year AS year, ceiling, coefficient, from_asset, to_asset
                 FROM {resources} ORDER BY milestone_year, carrier"
            ))?,
            "investmentGroups": self.rows(&format!(
                "SELECT name, milestone_year AS year, constraint_sense AS sense, rhs, invest_method
                 FROM {groups} ORDER BY milestone_year, name"
            ))?,
            "regionalCaps": regional_caps,
        }))
    }

    fn regional(&self, region: Option<&str>) -> ApiResult {
        let Catalog { technologies, activities, .. } = &self.catalog;
        let flow = &self.flow;
        let assets = self.rows(&format!(
            "SELECT asset, id AS name, name AS display_name, sector, subsector, 'Technology' AS entity_kind,
                    coalesce(nullif(regexp_extract(asset, '^tech__(CL[0-9]+)_', 1), ''), 'NL') AS region
             FROM {technologies}
             UNION ALL
             SELECT asset, name, name, activity_type, dispatch_type, 'Activity',
                    coalesce(nullif(regexp_extract(asset, '^act__(CL[0-9]+)_', 1), ''), node, 'NL')
             FROM {activities}
             ORDER BY asset"
        ))?;
        let region_of: HashMap<String, String> = assets
            .iter()
            .map(|row| (text(row, "asset"), text(row, "region")))
            .collect();
        let mut flows = self.rows(&format!(
            "SELECT from_asset, to_asset, carrier, is_transport FROM {flow} ORDER BY from_asset, to_asset"
        ))?;
        for row in &mut flows {
            for (asset, field) in [("from_asset", "from_region"), ("to_asset", "to_region")] {
                row[field] = json!(region_of.get(&text(row, asset)).cloned().unwrap_or_default());
            }
        }
        let connections = self.rows(&format!(
            "WITH metadata AS (SELECT asset, name AS infrastructure, subsector FROM {technologies}),
             regional_flows AS (
                SELECT flow.carrier,
                       regexp_extract(flow.from_asset, '^(?:tech|act)__(CL[0-9]+)_', 1) AS from_region,
                       regexp_extract(flow.to_asset, '^(?:tech|act)__(CL[0-9]+)_', 1) AS to_region,
                       coalesce(target.infrastructure, source.infrastructure) AS infrastructure,
                       coalesce(target.subsector, source.subsector) AS subsector
                FROM {flow} AS flow
                LEFT JOIN metadata AS source ON source.asset = flow.from_asset
                LEFT JOIN metadata AS target ON target.asset = flow.to_asset
             )
             SELECT from_region AS source, to_region AS target, carrier, count(*) AS flow_count,
                    count(DISTINCT infrastructure) AS infrastructure_count,
                    string_agg(DISTINCT infrastructure, ' Â· ' ORDER BY infrastructure) AS infrastructures,
                    string_agg(DISTINCT subsector, ', ' ORDER BY subsector) AS infrastructure_types
             FROM regional_flows
             WHERE from_region <> '' AND to_region <> '' AND from_region <> to_region
             GROUP BY ALL ORDER BY source, target, carrier"
        ))?;
        let region_ids: BTreeSet<String> = assets
            .iter()
            .map(|row| text(row, "region"))
            .filter(|id| !id.is_empty())
            .collect();
        let selected = region
            .map(str::to_owned)
            .or_else(|| region_ids.iter().next().cloned())
            .unwrap_or_else(|| "NL".to_owned());
        let in_region = |row: &Value, fields: [&str; 2], id: &str| fields.iter().any(|field| row[*field] == id);
        let regions: Vec<Value> = region_ids
            .iter()
            .map(|id| {
                let count = |kind: Option<&str>| {
                    assets
                        .iter()
                        .filter(|row| row["region"] == id.as_str())
                        .filter(|row| kind.is_none_or(|kind| row["entity_kind"] == kind))
                        .count()
                };
                json!({
                    "id": id,
                    "assetCount": count(None),
                    "technologyCount": count(Some("Technology")),
                    "activityCount": count(Some("Activity")),
                    "flowCount": flows.iter().filter(|row| in_region(row, ["from_region", "to_region"], id)).count(),
                    "connectionCount": connections.iter().filter(|row| in_region(row, ["source", "target"], id)).count(),
                })
            })
            .collect();
        let selected_assets: Vec<&Value> = assets.iter().filter(|row| row["region"] == selected.as_str()).collect();
        let mut sectors: Vec<(String, usize)> = Vec::new();
        for row in &selected_assets {
            let sector = text(row, "sector");
            if sector.is_empty() {
                continue;
            }
            match sectors.iter_mut().find(|(name, _)| *name == sector) {
                Some((_, count)) => *count += 1,
                None => sectors.push((sector, 1)),
            }
        }
        sectors.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        Ok(json!({
            "regional": region_ids.iter().any(|id| id.starts_with("CL")),
            "regions": regions,
            "selected": selected,
            "assets": selected_assets,
            "flows": flows.iter().filter(|row| in_region(row, ["from_region", "to_region"], &selected)).collect::<Vec<_>>(),
            "connections": connections,
            "selectedConnections": connections.iter().filter(|row| in_region(row, ["source", "target"], &selected)).collect::<Vec<_>>(),
            "sectors": sectors.into_iter().map(|(group, value)| json!({ "group": group, "value": value })).collect::<Vec<_>>(),
        }))
    }

    fn asset_graph(&self, request: &Request) -> ApiResult {
        let asset = request.required("asset")?;
        let Catalog { technologies, activities, .. } = &self.catalog;
        let links = query_rows(
            &self.connection,
            &format!(
                "SELECT from_asset, to_asset, carrier, is_transport, NULL::DOUBLE AS value FROM {}
                 WHERE from_asset = $1 OR to_asset = $1 ORDER BY carrier, from_asset, to_asset",
                self.flow
            ),
            &[&asset],
        )?;
        let info = query_rows(
            &self.connection,
            &format!(
                "WITH metadata AS (
                    SELECT asset, id AS source_name, name, sector, subsector, units,
                           process_type AS detail, 'Technology' AS entity_kind, 1 AS priority
                    FROM {technologies}
                    UNION ALL
                    SELECT asset, name, coalesce(nullif(label, ''), name), activity_type, dispatch_type, units,
                           activity_type, 'Activity', 2
                    FROM {activities}
                 )
                 SELECT metadata.* EXCLUDE (priority), input_asset.type AS tulipa_type
                 FROM metadata LEFT JOIN {} AS input_asset USING (asset)
                 WHERE metadata.asset = $1 ORDER BY priority LIMIT 1",
                self.asset
            ),
            &[&asset],
        )?
        .into_iter()
        .next();
        let info = match info {
            Some(info) => info,
            None => {
                let tulipa_type = query_rows(
                    &self.connection,
                    &format!("SELECT type FROM {} WHERE asset = $1 LIMIT 1", self.asset),
                    &[&asset],
                )?
                .first()
                .map(|row| row["type"].clone());
                json!({ "asset": asset, "name": asset, "entity_kind": "Asset", "tulipa_type": tulipa_type })
            }
        };
        Ok(json!({ "asset": asset, "info": info, "links": links }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures").join(name)
    }

    fn state() -> Arc<AppState> {
        let dir = std::env::temp_dir().join(format!("tulipa-ui-input-review-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        AppState::with_data_dir(dir)
    }

    fn review(state: &Arc<AppState>, dataset: &Path, query: &str) -> ApiResult {
        let dataset = dataset.canonicalize().unwrap();
        let dataset = dataset.to_string_lossy().trim_start_matches(r"\\?\").replace(' ', "%20");
        let request = Request::new("GET", &format!("/api/input-review?dataset={dataset}&{query}"), Vec::new());
        handle(state, &request).expect("handled")
    }

    #[test]
    fn generic_dataset_falls_back_to_asset_types() {
        let state = state();
        let tiny = fixture("Tiny");
        let summary = review(&state, &tiny, "section=summary").unwrap();
        assert_eq!(summary["summary"]["assets"], 6);
        assert_eq!(summary["summary"]["flows"], 5);
        assert_eq!(summary["summary"]["technologies"], 5);
        assert_eq!(summary["summary"]["activities"], 1);
        assert_eq!(summary["carriers"][0], json!({ "group": "electricity", "value": 5 }));
        assert_eq!(summary["assets"].as_array().unwrap().len(), 6);

        let stoichiometry = review(&state, &tiny, "section=stoichiometry&technology=ccgt").unwrap();
        let rows = stoichiometry["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["to_asset"], "demand");
        assert_eq!(rows[0]["coefficient"], 1.0);

        for section in ["system-map", "technologies", "policies", "regional"] {
            let payload = review(&state, &tiny, &format!("section={section}")).unwrap();
            assert!(payload.is_object(), "{section}");
        }
        let regional = review(&state, &tiny, "section=regional").unwrap();
        assert_eq!(regional["selected"], "NL");
        assert_eq!(regional["regional"], false);
        assert!(review(&state, &tiny, "section=nonsense").is_err());
    }

    #[test]
    fn metadata_files_describe_technologies_and_activities() {
        let root = std::env::temp_dir().join(format!("tulipa-ui-review-metadata-{}", std::process::id()));
        let metadata = root.join("metadata");
        std::fs::create_dir_all(&metadata).unwrap();
        for (file, content) in [
            ("asset.csv", "asset,type\ntech__CL01_Pv,producer\nact__CL01_Electricity,hub\n"),
            ("flow.csv", "from_asset,to_asset,carrier,is_transport\ntech__CL01_Pv,act__CL01_Electricity,Electricity,false\n"),
            ("metadata/technology-assets-2030.csv", "technology,asset,display_name,sector\nCL01_Pv,tech__CL01_Pv,Solar PV,Power\n"),
            ("metadata/technology-assets-2050.csv", "technology,asset,display_name,sector\nCL01_Pv,tech__CL01_Pv,Solar PV,Power\n"),
            ("metadata/activity-assets.csv", "activity,asset,units,activity_type\nElectricity,act__CL01_Electricity,[PJ],Energy\n"),
        ] {
            std::fs::write(root.join(file), content).unwrap();
        }
        let state = state();
        let summary = review(&state, &root, "section=summary").unwrap();
        assert_eq!(summary["sectors"], json!([{ "group": "Power", "value": 1 }]));
        assert_eq!(summary["carriers"], json!([{ "group": "Electricity", "value": 1 }]));
        let technologies = review(&state, &root, "section=technologies").unwrap();
        let years: Vec<_> = technologies["rows"].as_array().unwrap().iter().map(|row| row["year"].clone()).collect();
        assert_eq!(years, [json!(2030), json!(2050)]);
        let regional = review(&state, &root, "section=regional").unwrap();
        assert_eq!(regional["selected"], "CL01");
        assert_eq!(regional["regional"], true);
        let request = Request::new(
            "GET",
            &format!(
                "/api/input-asset-graph?dataset={}&asset=tech__CL01_Pv",
                root.canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\")
            ),
            Vec::new(),
        );
        let graph = handle(&state, &request).unwrap().unwrap();
        assert_eq!(graph["info"]["name"], "Solar PV");
        assert_eq!(graph["info"]["tulipa_type"], "producer");
        assert_eq!(graph["links"].as_array().unwrap().len(), 1);
        std::fs::remove_dir_all(root).ok();
    }
}
