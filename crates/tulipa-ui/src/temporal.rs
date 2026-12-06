//! Temporal preparation before the model is built: milestone-year selection,
//! full-hourly runs and representative-period clustering.

use duckdb::Connection;

use crate::util::{table_columns, table_exists, ApiError, ApiResult};

/// Where chronological profiles for clustering come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A raw `profiles` table (`profile_name, milestone_year, timestep, value`).
    ProfilesTable,
    /// `profiles_rep_periods` with one unclustered period per milestone year.
    SingleRepPeriod,
}

fn count(connection: &Connection, sql: &str) -> ApiResult<i64> {
    Ok(connection.query_row(sql, [], |row| row.get::<_, Option<i64>>(0))?.unwrap_or(0))
}

pub fn chronological_source(connection: &Connection) -> ApiResult<Option<Source>> {
    if table_exists(connection, "profiles") {
        let columns = table_columns(connection, "profiles");
        let has = |name: &str| columns.iter().any(|column| column == name);
        if has("profile_name") && has("timestep") && has("value") && (has("milestone_year") || has("year")) {
            return Ok(Some(Source::ProfilesTable));
        }
    }
    if table_exists(connection, "profiles_rep_periods") && table_exists(connection, "rep_periods_mapping") {
        let clustered = count(
            connection,
            "SELECT count(*) FROM (
                 SELECT milestone_year FROM rep_periods_mapping
                 GROUP BY milestone_year
                 HAVING count(DISTINCT period) <> 1 OR count(DISTINCT rep_period) <> 1)",
        )?;
        let years = count(connection, "SELECT count(DISTINCT milestone_year) FROM rep_periods_mapping")?;
        if clustered == 0 && years > 0 {
            return Ok(Some(Source::SingleRepPeriod));
        }
    }
    Ok(None)
}

/// Keep only the selected milestone years (port of the Julia runner's
/// `filter_solve_years!`).
pub fn filter_years(connection: &Connection, years: &[i64]) -> ApiResult<usize> {
    if years.is_empty() {
        return Ok(0);
    }
    let year_list = years.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    let mut statement = connection.prepare(
        "SELECT DISTINCT c.table_name FROM information_schema.columns AS c
         JOIN duckdb_tables() AS t ON t.table_name = c.table_name
         WHERE c.column_name = 'milestone_year' ORDER BY 1",
    )?;
    let tables: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for table in &tables {
        connection.execute_batch(&format!(
            "DELETE FROM {} WHERE milestone_year NOT IN ({year_list})",
            crate::util::sql_ident(table)
        ))?;
    }
    for (table, linked, keys) in [
        ("asset_commission", "asset_both", "linked.asset = commission.asset"),
        (
            "flow_commission",
            "flow_both",
            "linked.from_asset = commission.from_asset AND linked.to_asset = commission.to_asset",
        ),
    ] {
        if table_exists(connection, table) && table_exists(connection, linked) {
            // Flow vintages must also stay while an endpoint asset still has that vintage.
            let asset_link = if table == "flow_commission" && table_exists(connection, "asset_both") {
                " AND NOT EXISTS (SELECT 1 FROM asset_both AS a
                                  WHERE a.asset IN (commission.from_asset, commission.to_asset)
                                    AND a.commission_year = commission.commission_year)"
            } else {
                ""
            };
            connection.execute_batch(&format!(
                "DELETE FROM {table} AS commission
                 WHERE commission.commission_year NOT IN ({year_list})
                   AND NOT EXISTS (SELECT 1 FROM {linked} AS linked
                                   WHERE {keys} AND linked.commission_year = commission.commission_year){asset_link}"
            ))?;
        }
    }
    Ok(tables.len())
}

/// Create the long `profiles` table used by clustering
/// (`profile_name, milestone_year, scenario, timestep, value`).
fn build_profiles(connection: &Connection, source: Source) -> ApiResult<()> {
    match source {
        Source::ProfilesTable => {
            let columns = table_columns(connection, "profiles");
            let year = if columns.iter().any(|c| c == "milestone_year") { "milestone_year" } else { "year" };
            let scenario = if columns.iter().any(|c| c == "scenario") { "scenario" } else { "1" };
            connection.execute_batch(&format!(
                "CREATE OR REPLACE TABLE profiles AS
                 SELECT profile_name, CAST({year} AS INTEGER) AS milestone_year,
                        CAST({scenario} AS INTEGER) AS scenario,
                        CAST(timestep AS INTEGER) AS timestep, CAST(value AS DOUBLE) AS value
                 FROM profiles"
            ))?;
        }
        Source::SingleRepPeriod => {
            connection.execute_batch(
                "CREATE OR REPLACE TABLE profiles AS
                 SELECT p.profile_name, CAST(p.milestone_year AS INTEGER) AS milestone_year,
                        CAST(coalesce(m.scenario, 1) AS INTEGER) AS scenario,
                        CAST(p.timestep AS INTEGER) AS timestep, CAST(p.value AS DOUBLE) AS value
                 FROM profiles_rep_periods AS p
                 JOIN rep_periods_mapping AS m
                   ON p.milestone_year = m.milestone_year AND p.rep_period = m.rep_period",
            )?;
        }
    }
    Ok(())
}

/// Give every new representative period the partition of the original input.
fn expand_partitions(connection: &Connection) -> ApiResult<()> {
    for (table, keys) in [
        ("assets_rep_periods_partitions", "asset, milestone_year"),
        ("flows_rep_periods_partitions", "from_asset, to_asset, milestone_year"),
    ] {
        if !table_exists(connection, table)
            || !table_columns(connection, table).iter().any(|c| c == "rep_period")
        {
            continue;
        }
        let columns: Vec<String> = table_columns(connection, table)
            .into_iter()
            .filter(|column| column != "rep_period")
            .collect();
        let select = columns
            .iter()
            .map(|column| format!("t.{}", crate::util::sql_ident(column)))
            .collect::<Vec<_>>()
            .join(", ");
        connection.execute_batch(&format!(
            "CREATE OR REPLACE TABLE {table} AS
             WITH template AS (
                 SELECT * FROM {table}
                 QUALIFY row_number() OVER (PARTITION BY {keys} ORDER BY rep_period) = 1)
             SELECT {select}, d.rep_period
             FROM template AS t
             JOIN rep_periods_data AS d ON d.milestone_year = t.milestone_year"
        ))?;
    }
    Ok(())
}

/// Solve every milestone year at full chronological resolution: one
/// representative period that spans all time steps.
pub fn full_hourly(connection: &Connection) -> ApiResult<String> {
    let source = chronological_source(connection)?
        .ok_or_else(|| ApiError::bad_request("this dataset has no chronological profiles for a full-hourly run"))?;
    if source == Source::SingleRepPeriod {
        return Ok("The input already has one chronological period per year.".into());
    }
    build_profiles(connection, source)?;
    connection.execute_batch(
        "CREATE OR REPLACE TABLE profiles_rep_periods AS
         SELECT profile_name, milestone_year, 1 AS rep_period, timestep, value
         FROM profiles WHERE scenario = (SELECT min(scenario) FROM profiles);
         CREATE OR REPLACE TABLE rep_periods_data AS
         SELECT milestone_year, 1 AS rep_period, max(timestep) AS num_timesteps, 1.0 AS resolution
         FROM profiles GROUP BY milestone_year;
         CREATE OR REPLACE TABLE timeframe_data AS
         SELECT milestone_year, 1 AS period, num_timesteps FROM rep_periods_data;
         CREATE OR REPLACE TABLE rep_periods_mapping AS
         SELECT milestone_year, 1 AS period, 1 AS rep_period, 1.0 AS weight, 1 AS scenario
         FROM rep_periods_data;",
    )?;
    expand_partitions(connection)?;
    Ok("Built one full-resolution period per milestone year.".into())
}

#[derive(Clone, Debug)]
pub struct ClusterSettings {
    pub period_duration: usize,
    pub representative_periods: usize,
    pub method: String,
    pub distance: String,
    pub weight_type: String,
    pub seed: u64,
    pub extreme_periods: usize,
}

/// Extreme-period criteria in order of preference. Each picks the period with
/// the largest value of an expression over hourly sums of matching profiles.
const EXTREMES: &[(&str, &str)] = &[
    ("peak_netload", "max(demand - renewable)"),
    ("dunkelflaute", "-sum(renewable)"),
    ("peak_demand", "max(demand)"),
    ("renewable_surplus", "max(renewable - demand)"),
    ("max_ramp", "max(abs(netload_ramp))"),
];

/// Choose extreme periods from demand and renewable-availability profiles.
/// Returns `(period, criterion)` pairs for each milestone year.
fn extreme_periods(connection: &Connection, settings: &ClusterSettings) -> ApiResult<Vec<(i64, i64, String)>> {
    if settings.extreme_periods == 0 {
        return Ok(Vec::new());
    }
    let duration = settings.period_duration;
    let mut chosen: Vec<(i64, i64, String)> = Vec::new();
    for (criterion, score) in EXTREMES {
        let sql = format!(
            "WITH hourly AS (
                 SELECT milestone_year, ((timestep - 1) // {duration}) + 1 AS period, timestep,
                        coalesce(sum(value) FILTER (WHERE profile_name ILIKE '%demand%'), 0) AS demand,
                        coalesce(sum(value) FILTER (WHERE profile_name ILIKE '%avail%' OR profile_name ILIKE '%wind%'
                                                    OR profile_name ILIKE '%solar%' OR profile_name ILIKE '%pv%'), 0) AS renewable
                 FROM profiles WHERE scenario = (SELECT min(scenario) FROM profiles)
                 GROUP BY milestone_year, timestep),
             ramps AS (
                 SELECT *, (demand - renewable) - lag(demand - renewable) OVER (PARTITION BY milestone_year ORDER BY timestep) AS netload_ramp
                 FROM hourly),
             scored AS (
                 SELECT milestone_year, period, {score} AS score, count(*) AS hours
                 FROM ramps GROUP BY milestone_year, period)
             SELECT milestone_year, period FROM scored
             WHERE hours = {duration} AND score IS NOT NULL
             QUALIFY row_number() OVER (PARTITION BY milestone_year ORDER BY score DESC, period) <= {limit}",
            limit = settings.extreme_periods,
        );
        let mut statement = connection.prepare(&sql)?;
        let rows: Vec<(i64, i64)> = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut years_done: Vec<i64> = Vec::new();
        for (year, period) in rows {
            let per_year = chosen.iter().filter(|(y, _, _)| *y == year).count();
            if years_done.contains(&year) || per_year >= settings.extreme_periods {
                continue;
            }
            if !chosen.iter().any(|(y, p, _)| *y == year && *p == period) {
                chosen.push((year, period, (*criterion).to_owned()));
                years_done.push(year);
            }
        }
    }
    Ok(chosen)
}

/// Cluster chronological profiles into representative periods with
/// `tulipa-clustering`, then drop periods that received no weight.
pub fn cluster(connection: &Connection, settings: &ClusterSettings, log: &mut dyn FnMut(String)) -> ApiResult<()> {
    let source = chronological_source(connection)?.ok_or_else(|| {
        ApiError::bad_request(
            "this dataset has no chronological profiles to cluster; use input-defined periods instead",
        )
    })?;
    if settings.representative_periods == 0 || settings.period_duration == 0 {
        return Err(ApiError::bad_request("representative periods and period duration must be positive"));
    }
    if settings.extreme_periods >= settings.representative_periods {
        return Err(ApiError::bad_request("extreme periods must be fewer than representative periods"));
    }
    build_profiles(connection, source)?;
    let periods = count(
        connection,
        &format!("SELECT max(ceil(max_t / {}))::BIGINT FROM (SELECT max(timestep) AS max_t FROM profiles GROUP BY milestone_year)", settings.period_duration),
    )?;
    if (settings.representative_periods as i64) > periods {
        return Err(ApiError::bad_request(format!(
            "cannot choose {} representative periods from {periods} periods of {} time steps",
            settings.representative_periods, settings.period_duration
        )));
    }
    let extremes = extreme_periods(connection, settings)?;
    connection.execute_batch(
        "CREATE OR REPLACE TABLE native_extreme_periods (milestone_year INTEGER, period INTEGER, criterion VARCHAR)",
    )?;
    for (year, period, criterion) in &extremes {
        connection.execute(
            "INSERT INTO native_extreme_periods VALUES (?, ?, ?)",
            duckdb::params![year, period, criterion],
        )?;
        log(format!("Extreme period {period} ({criterion}) for {year}"));
    }
    if settings.extreme_periods > 0 && extremes.is_empty() {
        log("No demand or renewable profiles were recognised; clustering without extreme periods.".into());
    }
    crate::clustering::run(connection, settings, &extremes)?;
    renumber_active_periods(connection)?;
    expand_partitions(connection)?;
    let active = count(connection, "SELECT count(*) FROM rep_periods_data")?;
    log(format!(
        "Clustered profiles into {active} representative periods of {} time steps",
        settings.period_duration
    ));
    Ok(())
}

fn renumber_active_periods(connection: &Connection) -> ApiResult<()> {
    connection.execute_batch(
        "CREATE OR REPLACE TEMP TABLE t_active_rep_periods AS
         SELECT milestone_year, rep_period AS old_rep_period,
                row_number() OVER (PARTITION BY milestone_year ORDER BY rep_period) AS rep_period
         FROM (SELECT milestone_year, rep_period, sum(weight) AS weight
               FROM rep_periods_mapping GROUP BY milestone_year, rep_period)
         WHERE weight > 0;
         CREATE OR REPLACE TABLE profiles_rep_periods AS
         SELECT p.profile_name, p.milestone_year, a.rep_period, p.timestep, p.value
         FROM profiles_rep_periods AS p
         JOIN t_active_rep_periods AS a ON p.milestone_year = a.milestone_year AND p.rep_period = a.old_rep_period;
         CREATE OR REPLACE TABLE rep_periods_mapping AS
         SELECT m.milestone_year, m.period, a.rep_period, m.weight, m.scenario
         FROM rep_periods_mapping AS m
         JOIN t_active_rep_periods AS a ON m.milestone_year = a.milestone_year AND m.rep_period = a.old_rep_period
         WHERE m.weight > 0;
         CREATE OR REPLACE TABLE rep_periods_data AS
         SELECT d.milestone_year, a.rep_period, d.num_timesteps, d.resolution
         FROM rep_periods_data AS d
         JOIN t_active_rep_periods AS a ON d.milestone_year = a.milestone_year AND d.rep_period = a.old_rep_period;
         DROP TABLE t_active_rep_periods;",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn load(name: &str) -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        tulipa_energy_model::io::read_csv_folder_inferred(
            &connection,
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures").join(name),
        )
        .unwrap();
        connection
    }

    #[test]
    fn detects_chronological_profiles() {
        assert_eq!(chronological_source(&load("Tiny")).unwrap(), None);
        assert!(chronological_source(&load("Rolling Horizon")).unwrap().is_some());
    }

    #[test]
    fn filters_milestone_years() {
        let connection = load("Multi-year Investments");
        let before = count(&connection, "SELECT count(DISTINCT milestone_year) FROM rep_periods_data").unwrap();
        assert!(before > 1);
        let first = count(&connection, "SELECT min(milestone_year) FROM rep_periods_data").unwrap();
        filter_years(&connection, &[first]).unwrap();
        assert_eq!(count(&connection, "SELECT count(DISTINCT milestone_year) FROM rep_periods_data").unwrap(), 1);
        assert_eq!(count(&connection, "SELECT count(DISTINCT milestone_year) FROM asset_milestone").unwrap(), 1);
        assert!(
            count(
                &connection,
                "SELECT count(*) FROM asset_both AS a WHERE NOT EXISTS (
                     SELECT 1 FROM flow_commission AS f
                     WHERE a.asset IN (f.from_asset, f.to_asset) AND f.commission_year = a.commission_year)
                   AND EXISTS (SELECT 1 FROM flow_commission AS f WHERE a.asset IN (f.from_asset, f.to_asset))"
            )
            .unwrap()
                == 0
        );
    }
}
