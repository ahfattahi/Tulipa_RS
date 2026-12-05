use std::error::Error;
use std::fmt;

use duckdb::{params, Connection};
use serde_json::Value;

use crate::input_schemas::schema;
use crate::utils::quote_identifier;

#[derive(Debug)]
pub struct DataValidationError {
    pub error_messages: Vec<String>,
}

impl fmt::Display for DataValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "DataValidationException: The following issues were found in the data:"
        )?;
        for message in &self.error_messages {
            writeln!(f, "- {message}")?;
        }
        Ok(())
    }
}

impl Error for DataValidationError {}

fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn collect(connection: &Connection, messages: &mut Vec<String>, query: &str) -> duckdb::Result<()> {
    let mut statement = connection.prepare(query)?;
    messages.extend(
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<duckdb::Result<Vec<_>>>()?,
    );
    Ok(())
}

fn finish(messages: Vec<String>) -> Result<(), Box<dyn Error>> {
    if messages.is_empty() {
        Ok(())
    } else {
        Err(Box::new(DataValidationError {
            error_messages: messages,
        }))
    }
}

/// Validate normalized input using every rule in pinned upstream data-validation.jl.
/// Missing tables/columns fail fast; other violations are reported together.
pub fn validate_data(connection: &Connection) -> Result<(), Box<dyn Error>> {
    let schema = schema()?;
    let mut messages = Vec::new();
    for (table, columns) in &schema {
        let mut statement = connection.prepare(
            "SELECT column_name FROM duckdb_columns() WHERE table_name = ? ORDER BY column_index",
        )?;
        let existing = statement
            .query_map(params![table], |row| row.get::<_, String>(0))?
            .collect::<duckdb::Result<Vec<_>>>()?;
        if existing.is_empty() {
            messages.push(format!("Table '{table}' expected but not found"));
            continue;
        }
        for column in columns.as_object().ok_or("invalid table schema")?.keys() {
            if !existing.contains(column) {
                messages.push(format!("Column '{column}' is missing from table '{table}'"));
            }
        }
    }
    if !messages.is_empty() {
        return finish(messages);
    }
    for (table, keys) in [
        ("asset", "asset"),
        ("asset_both", "asset, milestone_year, commission_year"),
        ("asset_commission", "asset, commission_year"),
        ("asset_milestone", "asset, milestone_year"),
        ("assets_profiles", "asset, commission_year, profile_type"),
        (
            "assets_rep_periods_partitions",
            "asset, milestone_year, rep_period",
        ),
        ("assets_timeframe_partitions", "asset, milestone_year"),
        (
            "assets_timeframe_profiles",
            "asset, milestone_year, profile_type",
        ),
        ("flow", "from_asset, to_asset"),
        (
            "flow_both",
            "from_asset, to_asset, milestone_year, commission_year",
        ),
        ("flow_commission", "from_asset, to_asset, commission_year"),
        ("flow_milestone", "from_asset, to_asset, milestone_year"),
        (
            "flows_profiles",
            "from_asset, to_asset, milestone_year, profile_type",
        ),
        (
            "flows_rep_periods_partitions",
            "from_asset, to_asset, milestone_year, rep_period",
        ),
        ("investment_group_asset", "name, milestone_year"),
        (
            "profiles_rep_periods",
            "profile_name, milestone_year, rep_period, timestep",
        ),
        ("profiles_timeframe", "profile_name, milestone_year, period"),
        ("rep_periods_data", "milestone_year, rep_period"),
        (
            "rep_periods_mapping",
            "milestone_year, scenario, period, rep_period",
        ),
        ("stochastic_scenario", "scenario"),
        ("timeframe_data", "milestone_year, period"),
    ] {
        let values = keys
            .split(", ")
            .map(|key| {
                format!(
                    "{} || COALESCE(CAST({key} AS VARCHAR), 'missing')",
                    literal(&format!("{key}="))
                )
            })
            .collect::<Vec<_>>()
            .join(" || ', ' || ");
        collect(
            connection,
            &mut messages,
            &format!(
                "SELECT {} || {values} || ')' FROM {table} GROUP BY {keys} HAVING count(*) > 1",
                literal(&format!("Table {table} has duplicate entries for ("))
            ),
        )?;
    }
    for (table, columns) in &schema {
        for (column, attr) in columns.as_object().ok_or("invalid table schema")? {
            let Some(constraints) = attr.get("constraints") else {
                continue;
            };
            let name = quote_identifier(column);
            if let Some(choices) = constraints.get("oneOf").and_then(Value::as_array) {
                let values = choices
                    .iter()
                    .filter(|v| !v.is_null())
                    .map(|v| match v {
                        Value::String(s) => literal(s),
                        _ => v.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let null = if choices.iter().any(Value::is_null) {
                    ""
                } else {
                    " OR value IS NULL"
                };
                collect(
                    connection,
                    &mut messages,
                    &format!(
                        "SELECT {} || COALESCE(CAST(value AS VARCHAR), 'missing') || '''' \
                     FROM (SELECT {name} AS value FROM {}) WHERE value NOT IN ({values}){null}",
                        literal(&format!(
                            "Table '{table}' has bad value for column '{column}': '"
                        )),
                        quote_identifier(table)
                    ),
                )?;
            }
            if !matches!(
                attr.get("type").and_then(Value::as_str),
                Some("INTEGER" | "DOUBLE")
            ) {
                continue;
            }
            let mut conditions = Vec::new();
            let mut expected = Vec::new();
            for (key, op, description) in [("minimum", "<", ">="), ("maximum", ">", "<=")] {
                if let Some(limit) = constraints.get(key) {
                    conditions.push(format!("{name} {op} {limit}"));
                    expected.push(format!("{description} {limit}"));
                }
            }
            if !conditions.is_empty() {
                collect(
                    connection,
                    &mut messages,
                    &format!(
                        "SELECT {} || CAST({name} AS VARCHAR) || {} FROM {} \
                     WHERE {name} IS NOT NULL AND ({})",
                        literal(&format!(
                            "Table '{table}' has out-of-range value for column '{column}': '"
                        )),
                        literal(&format!("' (expected {})", expected.join(" and "))),
                        quote_identifier(table),
                        conditions.join(" OR ")
                    ),
                )?;
            }
        }
    }
    for (table, column) in [
        ("asset_commission", "investment_limit"),
        ("asset_commission", "investment_limit_storage_energy"),
        ("flow_commission", "investment_limit"),
    ] {
        collect(connection, &mut messages, &format!(
            "SELECT {} FROM duckdb_columns() WHERE table_name = {} AND column_name = {}",
            literal(&format!("Legacy column '{column}' found in '{table}'. Run 'uv run --with duckdb python utils/scripts/migrate-investment-limits.py'.")),
            literal(table), literal(column)
        ))?;
    }
    validate_limits(connection, &mut messages)?;
    for query in DOMAIN_RULES {
        collect(connection, &mut messages, query)?;
    }
    let probability: Option<f64> = connection.query_row(
        "SELECT sum(probability) FROM stochastic_scenario",
        [],
        |row| row.get(0),
    )?;
    if let Some(total) = probability {
        if (total - 1.0).abs() > 1e-3 {
            messages.push(format!("Sum of probabilities in 'stochastic_scenario' table is {total}, but should be approximately 1.0 (tolerance: 0.001)"));
        }
    }
    validate_bids(connection, &mut messages)?;
    let count: i64 = connection.query_row("SELECT count(*) FROM model_parameters", [], |row| {
        row.get(0)
    })?;
    if count != 1 {
        messages.push("Table 'model_parameters' must have exactly one row".into());
        return finish(messages);
    }
    let discount: Option<i32> =
        connection.query_row("SELECT discount_year FROM model_parameters", [], |row| {
            row.get(0)
        })?;
    let earliest: Option<i32> = connection.query_row(
        "SELECT min(milestone_year) FROM rep_periods_data",
        [],
        |row| row.get(0),
    )?;
    match (discount, earliest) {
        (None, _) => messages.push("The 'discount_year' in 'model_parameters' is required but missing. Provide a value, or call populate_with_defaults!.".into()),
        (Some(year), Some(min)) if year > min => messages.push(format!("The 'discount_year' ({year}) in 'model_parameters' must be less than or equal to the earliest milestone year ({min}).")),
        _ => {}
    }
    finish(messages)
}

fn validate_limits(connection: &Connection, messages: &mut Vec<String>) -> duckdb::Result<()> {
    for (table, keys, min, max) in [
        (
            "asset_commission",
            "asset, commission_year",
            "investment_min_limit",
            "investment_max_limit",
        ),
        (
            "asset_commission",
            "asset, commission_year",
            "investment_min_limit_storage_energy",
            "investment_max_limit_storage_energy",
        ),
        (
            "flow_commission",
            "from_asset, to_asset, commission_year",
            "investment_min_limit",
            "investment_max_limit",
        ),
        (
            "asset_milestone",
            "asset, milestone_year",
            "min_available_units",
            "max_available_units",
        ),
    ] {
        let values = keys
            .split(", ")
            .map(|key| {
                format!(
                    "{} || COALESCE(CAST({key} AS VARCHAR), 'missing')",
                    literal(&format!("{key}="))
                )
            })
            .collect::<Vec<_>>()
            .join(" || ', ' || ");
        collect(
            connection,
            messages,
            &format!(
            "SELECT {} || {values} || '): ' || {} || COALESCE(CAST({min} AS VARCHAR), 'missing') \
             || ', ' || {} || COALESCE(CAST({max} AS VARCHAR), 'missing') || '; violations: ' \
             || concat_ws(', ', CASE WHEN {min} < 0 THEN {} END, CASE WHEN {max} < 0 THEN {} END, \
             CASE WHEN {min} > {max} THEN {} END) || '.' \
             FROM {table} WHERE {min} < 0 OR {max} < 0 OR {min} > {max} ORDER BY {keys}",
            literal(&format!("Invalid limits in '{table}' for (")), literal(&format!("{min}=")),
            literal(&format!("{max}=")), literal(&format!("'{min}' is negative")),
            literal(&format!("'{max}' is negative")), literal(&format!("'{min}' > '{max}'"))
        ),
        )?;
    }
    for (table, keys, min, max, capacity, joins, active, integer) in [
        ("asset_commission", "c.asset, c.commission_year", "investment_min_limit", "investment_max_limit", "a.capacity",
         "LEFT JOIN asset a ON c.asset=a.asset LEFT JOIN asset_milestone m ON c.asset=m.asset AND c.commission_year=m.milestone_year",
         "m.investable AND a.type != 'consumer'", "a.investment_integer"),
        ("asset_commission", "c.asset, c.commission_year", "investment_min_limit_storage_energy", "investment_max_limit_storage_energy", "a.capacity_storage_energy",
         "LEFT JOIN asset a ON c.asset=a.asset LEFT JOIN asset_milestone m ON c.asset=m.asset AND c.commission_year=m.milestone_year",
         "m.investable AND a.type='storage' AND a.storage_method_energy='optimize_storage_capacity' AND a.vintage_method='aggregated'", "a.investment_integer_storage_energy"),
        ("flow_commission", "c.from_asset, c.to_asset, c.commission_year", "investment_min_limit", "investment_max_limit", "a.capacity",
         "LEFT JOIN flow a ON c.from_asset=a.from_asset AND c.to_asset=a.to_asset LEFT JOIN flow_milestone m ON c.from_asset=m.from_asset AND c.to_asset=m.to_asset AND c.commission_year=m.milestone_year",
         "m.investable AND a.is_transport", "a.investment_integer"),
    ] {
        let values = keys.split(", ").map(|key| format!("COALESCE(CAST({key} AS VARCHAR), 'missing')"))
            .collect::<Vec<_>>().join(" || ', ' || ");
        collect(connection, messages, &format!(
            "SELECT {} || {values} || ').' FROM {table} c {joins} WHERE {active} \
             AND c.{min} > 0 AND {capacity} = 0",
            literal(&format!("Positive '{min}' requires a capacity greater than zero for '{table}' at ("))
        ))?;
        collect(connection, messages, &format!(
            "SELECT {} || {values} || ').' FROM {table} c {joins} WHERE {active} AND {integer} \
             AND c.{max} IS NOT NULL AND {capacity} > 0 \
             AND ceil(c.{min}/{capacity}) > floor(c.{max}/{capacity})",
            literal(&format!("No integer investment units satisfy '{min}' and '{max}' for '{table}' at ("))
        ))?;
    }
    Ok(())
}

const DOMAIN_RULES: &[&str] = &[
    "SELECT printf('Flow (''%s'', ''%s'') is investable but is not a transport flow', f.from_asset, f.to_asset)
     FROM flow f LEFT JOIN flow_milestone m USING(from_asset,to_asset) WHERE NOT f.is_transport AND m.investable",
    "SELECT printf('Unexpected (flow=(''%s'', ''%s''), milestone_year=%d, commission_year=%d) in ''flow_both'' because ''flow_both'' should only contain transport flows.', b.from_asset,b.to_asset,b.milestone_year,b.commission_year)
     FROM flow_both b LEFT JOIN flow f USING(from_asset,to_asset) WHERE NOT f.is_transport",
    "SELECT printf('Table ''investment_group_asset_membership'' has invalid (group_name, milestone_year) = (''%s'', %d). Valid pairs should exist in (''investment_group_asset''.name, ''investment_group_asset''.milestone_year)', m.group_name,m.milestone_year)
     FROM investment_group_asset_membership m ANTI JOIN investment_group_asset g ON m.group_name=g.name AND m.milestone_year=g.milestone_year WHERE m.group_name IS NOT NULL AND m.milestone_year IS NOT NULL",
    "SELECT printf('Table ''investment_group_asset_membership'' column ''asset'' has invalid value ''%s''. Valid values should be among column ''asset'' of ''asset''', m.asset)
     FROM investment_group_asset_membership m ANTI JOIN asset a ON m.asset=a.asset WHERE m.asset IS NOT NULL",
    "SELECT printf('Group ''%s'' in ''investment_group_asset'' for milestone_year ''%d'' has no members in ''investment_group_asset_membership''', g.name,g.milestone_year)
     FROM investment_group_asset g LEFT JOIN investment_group_asset_membership m ON g.name=m.group_name AND g.milestone_year=m.milestone_year GROUP BY g.name,g.milestone_year HAVING count(m.asset)=0",
    "SELECT printf('Asset ''%s'' is in investment group ''%s'' for milestone_year ''%d'' but it is not ''asset_milestone.investable''', m.asset,m.group_name,g.milestone_year)
     FROM investment_group_asset_membership m LEFT JOIN investment_group_asset g ON m.group_name=g.name AND m.milestone_year=g.milestone_year LEFT JOIN asset_milestone a ON m.asset=a.asset AND g.milestone_year=a.milestone_year WHERE g.invest_method='use_only_investment_units' AND NOT a.investable",
    "SELECT printf('Unexpected (asset=''%s'', milestone_year=%d, commission_year=%d) in ''asset_both'' for an asset=''%s'' with vintage_method=''%s''. For this vintage method, rows in ''asset_both'' should have milestone_year=commission_year.', a.asset,b.milestone_year,b.commission_year,a.asset,a.vintage_method)
     FROM asset_both b LEFT JOIN asset a USING(asset) WHERE b.milestone_year != b.commission_year AND a.vintage_method='aggregated'",
    "SELECT printf('Unexpected (from_asset=''%s'', to_asset=''%s'', milestone_year=%d, commission_year=%d) in ''flow_both'' for an flow=(''%s'', ''%s'') with default vintage_method=''aggregated''. For this vintage method, rows in ''flow_both'' should have milestone_year=commission_year.', f.from_asset,f.to_asset,b.milestone_year,b.commission_year,f.from_asset,f.to_asset)
     FROM flow f LEFT JOIN flow_both b ON f.is_transport AND f.from_asset=b.from_asset AND f.to_asset=b.to_asset WHERE b.milestone_year != b.commission_year",
    "SELECT printf('Missing information in ''asset_both'': Asset ''%s'' has vintage_method=''%s'' but there is no row (asset=''%s'', milestone_year=%d, commission_year=%d). For this vintage method, rows in ''asset_both'' should have milestone_year=commission_year.', m.asset,a.vintage_method,m.asset,m.milestone_year,m.milestone_year)
     FROM asset_milestone m LEFT JOIN asset a USING(asset) LEFT JOIN asset_both b ON m.asset=b.asset AND m.milestone_year=b.milestone_year AND m.milestone_year=b.commission_year WHERE b.commission_year IS NULL AND a.vintage_method='aggregated'",
    "SELECT printf('Missing information in ''flow_both'': Flow (''%s'', ''%s'') currently only has vintage_method=''aggregated'' but there is no row (from_asset=''%s'', to_asset=''%s'', milestone_year=%d, commission_year=%d). For this vintage method, rows in ''flow_both'' should have milestone_year=commission_year.', m.from_asset,m.to_asset,m.from_asset,m.to_asset,m.milestone_year,m.milestone_year)
     FROM flow_milestone m LEFT JOIN flow f USING(from_asset,to_asset) LEFT JOIN flow_both b ON m.from_asset=b.from_asset AND m.to_asset=b.to_asset AND m.milestone_year=b.milestone_year AND m.milestone_year=b.commission_year WHERE b.commission_year IS NULL AND f.is_transport",
    "SELECT printf('Incorrect investment_max_limit = %s for investable storage asset ''%s'' with use_binary_storage_method = ''%s'' for milestone_year %d. The investment_max_limit at commission_year %s should be greater than 0 in ''asset_commission''.', coalesce(cast(c.investment_max_limit AS VARCHAR),'missing'),a.asset,a.use_binary_storage_method,m.milestone_year,coalesce(cast(c.commission_year AS VARCHAR),'missing'))
     FROM asset_milestone m LEFT JOIN asset_commission c ON m.asset=c.asset AND m.milestone_year=c.commission_year LEFT JOIN asset a ON m.asset=a.asset WHERE a.type='storage' AND m.investable AND a.use_binary_storage_method IS NOT NULL AND (c.investment_max_limit IS NULL OR c.investment_max_limit<=0)",
    "SELECT printf('Incorrect reactance = %s for flow (''%s'', ''%s'') for milestone_year %d in ''flow_milestone''. The reactance should be greater than 0.',cast(reactance AS VARCHAR),from_asset,to_asset,milestone_year)
     FROM flow_milestone WHERE reactance<=0",
    "SELECT printf('Incorrect use of dc-opf method for flow (''%s'', ''%s'') for milestone_year %d in ''flow_milestone''. This method can only be applied to non-investable transport flows.',m.from_asset,m.to_asset,m.milestone_year)
     FROM flow_milestone m LEFT JOIN flow f USING(from_asset,to_asset) WHERE m.dc_opf AND (NOT f.is_transport OR m.investable)",
    "SELECT printf('Incorrect use of vintage method ''%s'' for asset ''%s'' of type ''%s''. Consumer assets can only have ''aggregated'' vintage method.',vintage_method,asset,type)
     FROM asset WHERE vintage_method != 'aggregated' AND type='consumer'",
    "SELECT printf('Incorrect maximum_up_time = %s for asset ''%s'' in ''asset''. The maximum_up_time should be greater than or equal to minimum_up_time = %s.',cast(maximum_up_time AS VARCHAR),asset,cast(minimum_up_time AS VARCHAR))
     FROM asset WHERE maximum_up_time IS NOT NULL AND maximum_up_time<minimum_up_time ORDER BY asset",
    "SELECT printf('Missing commission_year = %d for asset ''%s'' in ''asset_commission'' given (asset ''%s'', milestone_year = %d, commission_year = %d) in ''asset_both''. The commission_year should match the one in ''asset_both''.',b.commission_year,b.asset,b.asset,b.milestone_year,b.commission_year)
     FROM asset_both b LEFT JOIN asset_commission c ON b.asset=c.asset AND b.commission_year=c.commission_year WHERE c.commission_year IS NULL",
    "SELECT printf('Unexpected commission_year = %d for asset ''%s'' in ''asset_commission''. The commission_year should match the one in ''asset_both''.',c.commission_year,c.asset)
     FROM asset_commission c LEFT JOIN asset_both b ON c.asset=b.asset AND c.commission_year=b.commission_year WHERE b.commission_year IS NULL",
    "SELECT printf('Missing commission_year = %d for the outgoing flow of asset ''%s'' in ''flow_commission'' given (asset ''%s'', milestone_year = %d, commission_year = %d) in ''asset_both''. The commission_year should match the one in ''asset_both''.',b.commission_year,b.asset,b.asset,b.milestone_year,b.commission_year)
     FROM asset_both b LEFT JOIN flow_commission c ON b.asset=c.from_asset AND b.commission_year=c.commission_year LEFT JOIN asset a ON b.asset=a.asset WHERE a.vintage_method='compact_efficiencies' AND c.commission_year IS NULL",
    "SELECT printf('Unexpected commission_year = %d for the outgoing flow of asset ''%s'' in ''flow_commission''. The commission_year should match the one in ''asset_both''.',c.commission_year,c.from_asset)
     FROM flow_commission c LEFT JOIN asset_both b ON c.from_asset=b.asset AND c.commission_year=b.commission_year LEFT JOIN asset a ON c.from_asset=a.asset WHERE a.vintage_method='compact_efficiencies' AND b.commission_year IS NULL",
    "SELECT printf('Investable asset ''%s'' with milestone_year=%d in ''asset_milestone'' does not have a corresponding entry (asset=''%s'', milestone_year=%d, commission_year=%d) in ''asset_both''.',m.asset,m.milestone_year,m.asset,m.milestone_year,m.milestone_year)
     FROM asset_milestone m LEFT JOIN asset_both b ON m.asset=b.asset AND m.milestone_year=b.milestone_year AND m.milestone_year=b.commission_year WHERE m.investable AND b.commission_year IS NULL",
    "SELECT printf('Flow (%s, %s) is associated with a ''commodity_price'' profile, so it should have flow_milestone.commodity_price > 0, but we found %s',m.from_asset,m.to_asset,cast(m.commodity_price AS VARCHAR))
     FROM flows_profiles p LEFT JOIN flow_milestone m USING(from_asset,to_asset) WHERE p.profile_type='commodity_price' AND m.commodity_price<=0",
];

fn validate_bids(connection: &Connection, messages: &mut Vec<String>) -> duckdb::Result<()> {
    let (years, periods): (i64, i64) = connection.query_row(
        "SELECT count(DISTINCT milestone_year), count(DISTINCT rep_period) FROM rep_periods_data",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    for (justification, query) in [
        (
            "consumer with unit commitment",
            "SELECT asset FROM asset WHERE type='consumer' AND unit_commitment='basic'",
        ),
        (
            "a loop flow",
            "SELECT DISTINCT from_asset FROM flow WHERE from_asset=to_asset",
        ),
        (
            "an incoming flow with negative operational_cost",
            "SELECT DISTINCT to_asset FROM flow_milestone WHERE operational_cost<0",
        ),
    ] {
        let mut statement = connection.prepare(query)?;
        let assets = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<duckdb::Result<Vec<_>>>()?;
        if assets.is_empty() {
            continue;
        }
        if years != 1 {
            messages.push(format!("Problem is assumed to have bids because at least 1 asset has {justification}, so it should have only 1 milestone_year, but found {years}"));
        }
        if periods != 1 {
            messages.push(format!("Problem is assumed to have bids because at least 1 asset has {justification}, so it should have only 1 representative period, but found {periods}"));
        }
        for asset in assets {
            // Upstream uses a Dict keyed by asset and retains the last joined row.
            let mut data = connection.prepare(
                "SELECT a.type, a.unit_commitment, a.unit_commitment_integer, a.consumer_balance_sense,
                 a.capacity, b.initial_units,
                 EXISTS(SELECT 1 FROM flow WHERE from_asset=a.asset AND to_asset=a.asset),
                 m.operational_cost,
                 EXISTS(SELECT 1 FROM assets_profiles WHERE asset=a.asset AND profile_type='demand'),
                 EXISTS(SELECT 1 FROM assets_rep_periods_partitions p LEFT JOIN rep_periods_data r
                 ON p.milestone_year=r.milestone_year AND p.rep_period=r.rep_period
                 WHERE p.asset=a.asset AND (p.specification!='uniform' OR p.partition!=r.num_timesteps))
                 FROM asset a LEFT JOIN asset_both b ON a.asset=b.asset
                 LEFT JOIN flow_milestone m ON m.to_asset=a.asset AND m.operational_cost<0 WHERE a.asset=?",
            )?;
            let rows = data
                .query_map(params![asset], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, f64>(4)?,
                        row.get::<_, Option<f64>>(5)?,
                        row.get::<_, bool>(6)?,
                        row.get::<_, Option<f64>>(7)?,
                        row.get::<_, bool>(8)?,
                        row.get::<_, bool>(9)?,
                    ))
                })?
                .collect::<duckdb::Result<Vec<_>>>()?;
            let Some((
                kind,
                uc,
                integer,
                sense,
                capacity,
                units,
                has_loop,
                cost,
                demand,
                partition,
            )) = rows.last()
            else {
                return Err(duckdb::Error::QueryReturnedNoRows);
            };
            let prefix =
                format!("Asset '{asset}' is a bid because it has {justification}, so it should");
            if kind != "consumer" || uc.as_deref() != Some("basic") {
                messages.push(format!(
                    "{prefix} have asset.type = 'consumer' and asset.unit_commitment = 'basic'"
                ));
            }
            if !integer {
                messages.push(format!(
                    "{prefix} have asset.unit_commitment_integer = true"
                ));
            }
            if sense.as_deref() != Some("==") {
                messages.push(format!(
                    "{prefix} have asset.consumer_balance_sense = \"==\", but found \"{}\"",
                    sense.as_deref().unwrap_or("missing")
                ));
            }
            if *capacity != 1.0 {
                messages.push(format!(
                    "{prefix} have asset.capacity = 1.0, but found {capacity:?}"
                ));
            }
            if *units != Some(1.0) {
                messages.push(format!(
                    "{prefix} have asset_both.initial_units = 1.0, but found {}",
                    units.map_or("missing".into(), |v| format!("{v:?}"))
                ));
            }
            if !has_loop {
                messages.push(format!("{prefix} have a loop flow, but found none"));
            }
            if cost.is_none() {
                messages.push(format!("{prefix} to have an incoming flow with negative operational_cost, but found none"));
            }
            if !demand {
                messages.push(format!("{prefix} have a profile in assets_profiles with profile_type = 'demand', but found none"));
            }
            if *partition {
                messages.push(format!("{prefix} has wrong asset partition. It should be uniform and equal to num_timesteps for all representative periods"));
            }
        }
    }
    Ok(())
}
