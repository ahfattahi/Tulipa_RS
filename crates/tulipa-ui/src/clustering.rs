//! Adapter between the run pipeline and the `tulipa-clustering` crate.
//!
//! Each milestone year is clustered on its own so that extreme periods (given
//! to the crate as initial representatives) and the seeded k-medoids start can
//! differ per year, as in the Julia runner's `apply_native_clustering!`.

use duckdb::Connection;
use tulipa_clustering::{
    cluster, ClusterOptions, ClusteringMethod, DataTable, Distance, ProfilesTableLayout, Rng, SeedingInit,
    WeightType,
};

use crate::temporal::ClusterSettings;
use crate::util::{ApiError, ApiResult};

const INPUT: &str = "tulipa_clustering_input";
const SCHEMA: &str = "tulipa_clustering_out";
const OUTPUTS: [&str; 4] = ["profiles_rep_periods", "rep_periods_mapping", "rep_periods_data", "timeframe_data"];

fn method(name: &str) -> ApiResult<ClusteringMethod> {
    match name.to_ascii_lowercase().replace('-', "_").as_str() {
        "k_medoids" | "kmedoids" => Ok(ClusteringMethod::KMedoids),
        "k_means" | "kmeans" => Ok(ClusteringMethod::KMeans),
        "convex_hull" => Ok(ClusteringMethod::ConvexHull),
        "convex_hull_with_null" => Ok(ClusteringMethod::ConvexHullWithNull),
        "conical_hull" => Ok(ClusteringMethod::ConicalHull),
        other => Err(ApiError::bad_request(format!("unknown clustering method '{other}'"))),
    }
}

fn distance(name: &str) -> ApiResult<Distance> {
    match name.to_ascii_lowercase().as_str() {
        "euclidean" | "" => Ok(Distance::Euclidean),
        "cosine" | "cosinedist" => Ok(Distance::CosineDist),
        "sqeuclidean" => Ok(Distance::SqEuclidean),
        "cityblock" | "manhattan" => Ok(Distance::Cityblock),
        other => Err(ApiError::bad_request(format!("unknown clustering distance '{other}'"))),
    }
}

fn weight_type(name: &str) -> ApiResult<WeightType> {
    match name.to_ascii_lowercase().as_str() {
        "dirac" | "" => Ok(WeightType::Dirac),
        "convex" => Ok(WeightType::Convex),
        "conical" => Ok(WeightType::Conical),
        "conical_bounded" => Ok(WeightType::ConicalBounded),
        other => Err(ApiError::bad_request(format!("unknown weight type '{other}'"))),
    }
}

fn cluster_error(error: tulipa_clustering::Error) -> ApiError {
    ApiError::bad_request(format!("clustering failed: {error}"))
}

/// Profiles of the extreme periods of `year` (first scenario only), renumbered
/// 1..n as the crate expects for initial representatives.
fn initial_representatives(connection: &Connection, periods: &[i64], duration: usize) -> ApiResult<DataTable> {
    if periods.is_empty() {
        return Ok(DataTable::new());
    }
    let selected = periods
        .iter()
        .enumerate()
        .map(|(index, period)| format!("({}, {period})", index + 1))
        .collect::<Vec<_>>()
        .join(", ");
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TEMP TABLE tulipa_clustering_initial AS
         WITH selected(period, source_period) AS (VALUES {selected})
         SELECT CAST(s.period AS BIGINT) AS period,
                CAST(((p.timestep - 1) % {duration}) + 1 AS BIGINT) AS timestep,
                p.profile_name, p.milestone_year, p.scenario, p.value
         FROM {INPUT} AS p
         JOIN selected AS s ON ((p.timestep - 1) // {duration}) + 1 = s.source_period
         WHERE p.scenario = (SELECT min(scenario) FROM {INPUT})
         ORDER BY s.period, p.profile_name, timestep"
    ))?;
    let (table, _) =
        tulipa_clustering::read_table(connection, "tulipa_clustering_initial").map_err(cluster_error)?;
    connection.execute_batch("DROP TABLE tulipa_clustering_initial")?;
    Ok(table)
}

/// Seeded random k-medoids start among the non-extreme complete periods
/// (1-based), like the Julia runner's shuffled `setdiff(1:365, extreme_days)`.
fn medoid_seeds(complete_periods: usize, extremes: &[i64], k: usize, seed: u64) -> Option<Vec<usize>> {
    let candidates: Vec<usize> = (1..=complete_periods)
        .filter(|period| !extremes.contains(&(*period as i64)))
        .collect();
    if k == 0 || candidates.len() < k {
        return None;
    }
    let mut rng = Rng::new(seed);
    let picks = rng.sample_without_replacement(candidates.len(), k);
    Some(picks.into_iter().map(|index| candidates[index]).collect())
}

fn schema_columns(connection: &Connection, table: &str) -> ApiResult<Vec<String>> {
    let mut statement = connection.prepare(
        "SELECT column_name FROM information_schema.columns
         WHERE table_schema = ? AND table_name = ? ORDER BY ordinal_position",
    )?;
    let columns = statement
        .query_map([SCHEMA, table], |row| row.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    Ok(columns)
}

fn query_i64s(connection: &Connection, sql: &str) -> ApiResult<Vec<i64>> {
    let mut statement = connection.prepare(sql)?;
    let values = statement
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<Result<_, _>>()?;
    Ok(values)
}

/// Copy the crate's output for one year into the main tables, adding
/// `milestone_year` where the crate did not write it.
fn collect_year(connection: &Connection, year: i64, first: bool) -> ApiResult<()> {
    for table in OUTPUTS {
        let qualified = format!("{SCHEMA}.{table}");
        let columns = schema_columns(connection, table)?;
        let select = if columns.iter().any(|column| column == "milestone_year") {
            format!("SELECT * FROM {qualified}")
        } else {
            format!("SELECT *, CAST({year} AS BIGINT) AS milestone_year FROM {qualified}")
        };
        if first {
            connection.execute_batch(&format!("CREATE OR REPLACE TABLE main.{table} AS {select}"))?;
        } else {
            connection.execute_batch(&format!("INSERT INTO main.{table} BY NAME {select}"))?;
        }
    }
    Ok(())
}

pub fn run(connection: &Connection, settings: &ClusterSettings, extremes: &[(i64, i64, String)]) -> ApiResult<()> {
    let method = method(&settings.method)?;
    let distance = distance(&settings.distance)?;
    let weight_type = weight_type(&settings.weight_type)?;
    let duration = settings.period_duration;
    let layout = ProfilesTableLayout::builder()
        .year("milestone_year")
        .cols_to_crossby(["scenario"])
        .build();
    let years = query_i64s(connection, "SELECT DISTINCT milestone_year FROM profiles ORDER BY 1")?;
    if years.is_empty() {
        return Err(ApiError::bad_request("there are no profiles to cluster"));
    }
    connection.execute_batch(&format!("CREATE SCHEMA IF NOT EXISTS {SCHEMA}"))?;
    let result = (|| -> ApiResult<()> {
        for (index, &year) in years.iter().enumerate() {
            connection.execute_batch(&format!(
                "CREATE OR REPLACE TABLE {INPUT} AS
                 SELECT profile_name, milestone_year, scenario, timestep, value
                 FROM profiles WHERE milestone_year = {year}"
            ))?;
            let year_extremes: Vec<i64> = extremes
                .iter()
                .filter(|(y, _, _)| *y == year)
                .map(|(_, period, _)| *period)
                .collect();
            let max_timestep = query_i64s(connection, &format!("SELECT max(timestep) FROM {INPUT}"))?
                .first()
                .copied()
                .unwrap_or(0) as usize;
            let complete = max_timestep / duration;
            let incomplete = usize::from(max_timestep % duration != 0);
            let mut options = ClusterOptions {
                input_profile_table_name: INPUT.into(),
                database_schema: SCHEMA.into(),
                method,
                distance,
                weight_type,
                layout: layout.clone(),
                initial_representatives: initial_representatives(connection, &year_extremes, duration)?,
                ..ClusterOptions::default()
            };
            options.clustering_params.seed = settings.seed;
            if method == ClusteringMethod::KMedoids {
                let k = settings
                    .representative_periods
                    .saturating_sub(year_extremes.len() + incomplete);
                options.clustering_params.init =
                    medoid_seeds(complete, &year_extremes, k, settings.seed).map(SeedingInit::Indices);
            }
            cluster(connection, duration as i64, settings.representative_periods, &options)
                .map_err(cluster_error)?;
            collect_year(connection, year, index == 0)?;
        }
        Ok(())
    })();
    connection.execute_batch(&format!("DROP TABLE IF EXISTS {INPUT}; DROP SCHEMA IF EXISTS {SCHEMA} CASCADE;"))?;
    result?;
    // The model expects these columns and types.
    connection.execute_batch(
        "CREATE OR REPLACE TABLE rep_periods_data AS
         SELECT CAST(milestone_year AS INTEGER) AS milestone_year, CAST(rep_period AS INTEGER) AS rep_period,
                CAST(num_timesteps AS INTEGER) AS num_timesteps, CAST(resolution AS DOUBLE) AS resolution
         FROM rep_periods_data;
         CREATE OR REPLACE TABLE rep_periods_mapping AS
         SELECT CAST(milestone_year AS INTEGER) AS milestone_year, CAST(period AS INTEGER) AS period,
                CAST(rep_period AS INTEGER) AS rep_period, CAST(weight AS DOUBLE) AS weight,
                CAST(scenario AS INTEGER) AS scenario
         FROM rep_periods_mapping;
         CREATE OR REPLACE TABLE timeframe_data AS
         SELECT CAST(milestone_year AS INTEGER) AS milestone_year, CAST(period AS INTEGER) AS period,
                CAST(num_timesteps AS INTEGER) AS num_timesteps
         FROM timeframe_data;
         CREATE OR REPLACE TABLE profiles_rep_periods AS
         SELECT profile_name, CAST(milestone_year AS INTEGER) AS milestone_year,
                CAST(rep_period AS INTEGER) AS rep_period, CAST(timestep AS INTEGER) AS timestep,
                CAST(value AS DOUBLE) AS value
         FROM profiles_rep_periods;",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medoid_seeds_skip_extremes_and_are_deterministic() {
        let seeds = medoid_seeds(10, &[3, 7], 4, 42).unwrap();
        assert_eq!(seeds.len(), 4);
        assert!(seeds.iter().all(|s| (1..=10).contains(s) && *s != 3 && *s != 7));
        assert_eq!(seeds, medoid_seeds(10, &[3, 7], 4, 42).unwrap());
        assert!(medoid_seeds(3, &[1], 3, 1).is_none());
    }
}
