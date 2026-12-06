//! Port of `src/convenience.jl` of TulipaClustering.jl 0.5.3 (high-level entry points).

use duckdb::Connection;

use crate::cluster::split_into_periods;
use crate::data_validation::{validate_data, ValidationOptions};
use crate::distances::Distance;
use crate::error::{Error, Result};
use crate::find_representative_periods::{
    find_representative_periods, ClusteringMethod, ClusteringParams,
    FindRepresentativePeriodsOptions,
};
use crate::io::{read_table, write_grouped_with_types, GroupClusteringResult, GroupMetadata};
use crate::profiles_table_layout::ProfilesTableLayout;
use crate::table::{group_rows, Cell, DataTable};
use crate::weight_fitting::{fit_rep_period_weights_for_result, WeightFittingParams, WeightType};

/// Options of [`cluster`] (Julia keyword arguments of `cluster!`).
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterOptions {
    /// Schema of the input table (`""` = default schema).
    pub input_database_schema: String,
    /// Name of the input profiles table (default `"profiles"`).
    pub input_profile_table_name: String,
    /// Schema of the output tables (`""` = default schema).
    pub database_schema: String,
    pub drop_incomplete_last_period: bool,
    /// Default [`ClusteringMethod::KMedoids`].
    pub method: ClusteringMethod,
    /// Default [`Distance::Euclidean`].
    pub distance: Distance,
    /// Initial (forced) representatives: long table with the same columns as the
    /// profiles table plus the period column. Empty = none.
    pub initial_representatives: DataTable,
    pub layout: ProfilesTableLayout,
    /// Default [`WeightType::Dirac`].
    pub weight_type: WeightType,
    /// Weight fitting tolerance (default `1e-2`).
    pub tol: f64,
    pub clustering_params: ClusteringParams,
    pub weight_fitting_params: WeightFittingParams,
}

impl Default for ClusterOptions {
    fn default() -> Self {
        ClusterOptions {
            input_database_schema: String::new(),
            input_profile_table_name: "profiles".to_string(),
            database_schema: String::new(),
            drop_incomplete_last_period: false,
            method: ClusteringMethod::KMedoids,
            distance: Distance::Euclidean,
            initial_representatives: DataTable::new(),
            layout: ProfilesTableLayout::default(),
            weight_type: WeightType::Dirac,
            tol: 1e-2,
            clustering_params: ClusteringParams::default(),
            weight_fitting_params: WeightFittingParams::default(),
        }
    }
}

impl ClusterOptions {
    fn table_ref(&self) -> String {
        if self.input_database_schema.is_empty() {
            self.input_profile_table_name.clone()
        } else {
            format!(
                "{}.{}",
                self.input_database_schema, self.input_profile_table_name
            )
        }
    }
}

/// Clusters the profiles table of `connection` into `num_rps` representative
/// periods of `period_duration` time steps per group of `layout.cols_to_groupby`
/// and writes `profiles_rep_periods`, `rep_periods_mapping`, `rep_periods_data`
/// and `timeframe_data` (`cluster!`).
pub fn cluster(
    connection: &Connection,
    period_duration: i64,
    num_rps: usize,
    options: &ClusterOptions,
) -> Result<Vec<GroupClusteringResult>> {
    let layout = &options.layout;
    validate_data(
        connection,
        &ValidationOptions {
            input_database_schema: &options.input_database_schema,
            profiles_table_name: &options.input_profile_table_name,
            layout,
            initial_representatives: &options.initial_representatives,
            fail_fast: false,
        },
    )?;
    let (mut profiles, types) = read_table(connection, &options.table_ref())?;
    split_into_periods(&mut profiles, Some(period_duration), layout)?;

    let groups = group_rows(&profiles, &layout.cols_to_groupby)?;
    let mut results = Vec::with_capacity(groups.len());
    for group in groups {
        let key: Vec<(String, Cell)> = layout
            .cols_to_groupby
            .iter()
            .cloned()
            .zip(group.key.iter().cloned())
            .collect();
        let mut data = profiles.take_rows(&group.rows);
        let metadata = update_period_numbers_using_crossby_cols(&mut data, &group.key, layout)?;
        let initial_representatives =
            initial_representatives_for_group(&options.initial_representatives, &key, layout)?;
        let mut result = find_representative_periods(
            &data,
            num_rps,
            &FindRepresentativePeriodsOptions {
                drop_incomplete_last_period: options.drop_incomplete_last_period,
                method: options.method,
                distance: options.distance,
                initial_representatives,
                layout: layout.clone(),
                params: options.clustering_params.clone(),
            },
        )?;
        results.push(GroupClusteringResult {
            key,
            metadata,
            result: {
                fit_rep_period_weights_for_result(
                    &mut result,
                    options.weight_type,
                    options.tol,
                    &options.weight_fitting_params,
                )?;
                result
            },
        });
    }
    write_grouped_with_types(
        connection,
        &results,
        num_rps,
        &options.database_schema,
        layout,
        &types,
    )?;
    Ok(results)
}

fn max_period(table: &DataTable, period_col: &str) -> Result<i64> {
    table
        .column(period_col)
        .ok_or_else(|| {
            Error::Argument(format!(
                "column name :{period_col} not found in the data frame"
            ))
        })?
        .iter()
        .map(|c| {
            c.as_i64().ok_or_else(|| {
                Error::Argument(format!(
                    "Column `{period_col}` must contain integers, found `{c}`"
                ))
            })
        })
        .try_fold(None, |acc: Option<i64>, v| {
            let v = v?;
            Ok::<_, Error>(Some(acc.map_or(v, |a| a.max(v))))
        })?
        .ok_or_else(|| {
            Error::Argument("reducing over an empty collection is not allowed".to_string())
        })
}

fn shift_periods_by_cross_group(
    table: &mut DataTable,
    layout: &ProfilesTableLayout,
    shift: i64,
) -> Result<Vec<crate::table::Group>> {
    let cross_groups = group_rows(table, &layout.cols_to_crossby)?;
    let col = table.column_mut(&layout.period).ok_or_else(|| {
        Error::Argument(format!(
            "column name :{} not found in the data frame",
            layout.period
        ))
    })?;
    for (idx, cross_group) in cross_groups.iter().enumerate() {
        for &r in &cross_group.rows {
            let p = col[r].as_i64().expect("validated integer period");
            col[r] = Cell::Int(p + shift * idx as i64);
        }
    }
    Ok(cross_groups)
}

/// `_update_period_numbers_using_crossby_cols!` for a single group.
fn update_period_numbers_using_crossby_cols(
    data: &mut DataTable,
    group_values: &[Cell],
    layout: &ProfilesTableLayout,
) -> Result<GroupMetadata> {
    let num_periods = max_period(data, &layout.period)?;
    let cross_groups = shift_periods_by_cross_group(data, layout, num_periods)?;
    let cross_values_list = cross_groups
        .iter()
        .map(|g| {
            layout
                .cols_to_crossby
                .iter()
                .map(|c| {
                    (
                        c.clone(),
                        data.column(c).expect("cross column")[g.rows[0]].clone(),
                    )
                })
                .collect()
        })
        .collect();
    if !layout.cols_to_crossby.is_empty() {
        for col in &layout.cols_to_crossby {
            data.remove_column(col);
        }
        data.move_to_front(&layout.cols_to_groupby);
    }
    Ok(GroupMetadata {
        group_values: group_values.to_vec(),
        num_periods: usize::try_from(num_periods).map_err(|_| {
            Error::Domain(format!(
                "Column `{}` must contain positive period numbers",
                layout.period
            ))
        })?,
        cross_values_list,
    })
}

/// `_get_initial_representatives_for_group`.
fn initial_representatives_for_group(
    initial_representatives: &DataTable,
    group_key: &[(String, Cell)],
    layout: &ProfilesTableLayout,
) -> Result<DataTable> {
    if initial_representatives.is_empty() {
        return Ok(DataTable::new());
    }
    let mut mask = vec![true; initial_representatives.nrows()];
    for (col, value) in group_key {
        let values = initial_representatives.column(col).ok_or_else(|| {
            Error::Argument(format!("column name :{col} not found in the data frame"))
        })?;
        for (m, v) in mask.iter_mut().zip(values) {
            *m &= v == value;
        }
    }
    let mut per_group = initial_representatives.filter_rows(&mask);
    if per_group.is_empty() {
        return Ok(DataTable::new());
    }
    if layout.cols_to_crossby.is_empty() {
        return Ok(per_group);
    }
    let num_initial_periods = max_period(&per_group, &layout.period)?;
    shift_periods_by_cross_group(&mut per_group, layout, num_initial_periods)?;
    for col in &layout.cols_to_crossby {
        per_group.remove_column(col);
    }
    let mut front = vec![layout.period.clone()];
    front.extend(layout.cols_to_groupby.iter().cloned());
    per_group.move_to_front(&front);
    Ok(per_group)
}

/// Clusters into a single representative period spanning the whole horizon
/// (`dummy_cluster!`). The period duration is the maximum time step of the
/// input table given by `options.input_database_schema` /
/// `options.input_profile_table_name`.
pub fn dummy_cluster(
    connection: &Connection,
    options: &ClusterOptions,
) -> Result<Vec<GroupClusteringResult>> {
    let period_duration: Option<i64> = connection.query_row(
        &format!(
            "SELECT CAST(MAX({}) AS BIGINT) AS max_timestep FROM {}",
            options.layout.timestep,
            options.table_ref()
        ),
        [],
        |row| row.get(0),
    )?;
    let period_duration = period_duration
        .ok_or_else(|| Error::Argument("the profiles table has no time steps".to_string()))?;
    cluster(connection, period_duration, 1, options)
}

/// Options of [`transform_wide_to_long`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WideToLongOptions {
    /// Columns kept as identifiers (default `["year", "timestep"]`).
    pub exclude_columns: Vec<String>,
    /// Name of the new column holding the former column names (default `"profile_name"`).
    pub name_column: String,
    /// Name of the new value column (default `"value"`).
    pub value_column: String,
}

impl Default for WideToLongOptions {
    fn default() -> Self {
        WideToLongOptions {
            exclude_columns: vec!["year".to_string(), "timestep".to_string()],
            name_column: "profile_name".to_string(),
            value_column: "value".to_string(),
        }
    }
}

/// Unpivots `wide_table_name` into `long_table_name` (`transform_wide_to_long!`).
pub fn transform_wide_to_long(
    connection: &Connection,
    wide_table_name: &str,
    long_table_name: &str,
    options: &WideToLongOptions,
) -> Result<()> {
    if options.exclude_columns.is_empty() {
        return Err(Error::Assertion("length(exclude_columns) > 0".to_string()));
    }
    let exclude_str = options.exclude_columns.join(", ");
    connection.execute_batch(&format!(
        "CREATE OR REPLACE TABLE {long_table_name} AS
        UNPIVOT {wide_table_name}
        ON COLUMNS(* EXCLUDE ({exclude_str}))
        INTO
            NAME {name}
            VALUE {value}
        ORDER BY {name}, {exclude_str}
        ",
        name = options.name_column,
        value = options.value_column,
    ))?;
    Ok(())
}
