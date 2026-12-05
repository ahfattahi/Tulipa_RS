use std::error::Error;
use std::io;

use duckdb::Connection;

use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{Constraint, ModelBuilder, VariableId};
use crate::model_preparation::{highest_resolution_flow_terms, RepPeriodProfiles};

fn lookup(id: i64, len: usize, table: &str) -> Result<usize, io::Error> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < len)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid {table} index {id}"),
            )
        })
}

pub fn add_units_on_limits(
    connection: &Connection,
    model: &mut ModelBuilder,
    units_on: &[VariableId],
    aggregated: &[AffineExpression],
    compact: &[AffineExpression],
) -> Result<Vec<usize>, Box<dyn Error>> {
    let mut result = Vec::new();
    for (table, expression_table, expressions, name) in [
        (
            "cons_limit_units_on_aggregated_vintage_method",
            "expr_available_asset_units_aggregated_vintage_method",
            aggregated,
            "limit_units_on_aggregated_vintage_method",
        ),
        (
            "cons_limit_units_on_compact_vintage_method",
            "expr_available_asset_units_compact_vintage_method",
            compact,
            "limit_units_on_compact_vintage_method",
        ),
    ] {
        let query = format!(
            "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                    c.time_block_end, e.id
             FROM {table} c LEFT JOIN {expression_table} e
               ON c.asset = e.asset AND c.milestone_year = e.milestone_year
             ORDER BY c.id, e.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut pending: Vec<(i64, Constraint, Vec<(VariableId, f64)>)> = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if pending.last().map(|r| r.0) != Some(id) {
                let asset: String = row.get(1)?;
                let year: i32 = row.get(2)?;
                let period: i32 = row.get(3)?;
                let start: i32 = row.get(4)?;
                let end: i32 = row.get(5)?;
                pending.push((
                    id,
                    Constraint {
                        name: format!("{name}[{asset},{year},{period},{start}:{end}]"),
                        lower: f64::NEG_INFINITY,
                        upper: 0.0,
                    },
                    vec![(units_on[lookup(id, units_on.len(), "var_units_on")?], 1.0)],
                ));
            }
            let available_id: i64 = row.get(6)?;
            let expression =
                &expressions[lookup(available_id, expressions.len(), expression_table)?];
            let (_, constraint, terms) = pending.last_mut().expect("row was inserted");
            constraint.upper += expression.constant;
            terms.extend(
                expression
                    .terms
                    .iter()
                    .map(|&(variable, coefficient)| (variable, -coefficient)),
            );
        }
        for (_, constraint, terms) in pending {
            result.push(model.add_constraint(constraint, &terms)?);
        }
    }
    Ok(result)
}

pub fn add_commitment_output_limits(
    connection: &Connection,
    model: &mut ModelBuilder,
    units_on: &[VariableId],
    flows: &[VariableId],
) -> Result<Vec<usize>, Box<dyn Error>> {
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut result = Vec::new();
    for (table, name, minimum) in [
        (
            "cons_min_output_flow_with_unit_commitment",
            "min_output_flow_with_unit_commitment",
            true,
        ),
        (
            "cons_max_output_flow_with_unit_commitment",
            "max_output_flow_with_unit_commitment",
            false,
        ),
    ] {
        let query = format!(
            "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                    c.time_block_end, a.capacity, a.min_operating_point, p.profile_name
             FROM {table} c LEFT JOIN asset a ON c.asset = a.asset
             LEFT JOIN assets_profiles p ON c.asset = p.asset AND c.milestone_year = p.commission_year
                AND (p.profile_type = 'availability' OR (a.type = 'consumer' AND p.profile_type = 'demand'))
             ORDER BY c.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut pending = Vec::new();
        let mut factors = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if usize::try_from(id).ok() != Some(pending.len() + 1) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid {table} index {id}"),
                )
                .into());
            }
            let asset: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let period: i32 = row.get(3)?;
            let start: i32 = row.get(4)?;
            let end: i32 = row.get(5)?;
            let capacity: f64 = row.get(6)?;
            let operating_point: f64 = row.get(7)?;
            let profile: Option<String> = row.get(8)?;
            let factor = capacity
                * profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)?
                * if minimum { operating_point } else { 1.0 };
            factors.push(factor);
            pending.push((
                Constraint {
                    name: format!("{name}[{asset},{year},{period},{start}:{end}]"),
                    lower: if minimum { 0.0 } else { f64::NEG_INFINITY },
                    upper: if minimum { f64::INFINITY } else { 0.0 },
                },
                Vec::new(),
            ));
        }
        let flow_terms = highest_resolution_flow_terms(
            connection,
            table,
            "var_flow",
            flows,
            pending.len(),
            "from_asset",
            false,
        )?;
        for ((_, terms), flow_terms) in pending.iter_mut().zip(flow_terms) {
            terms.extend(flow_terms);
        }
        let intersections = crate::expressions::intersection::grouped_variable_intersections(
            connection,
            table,
            "var_units_on",
            units_on,
            crate::expressions::intersection::AggregationStrategy::Mean,
        )?;
        for (position, terms) in intersections.into_iter().enumerate() {
            pending[position].1.extend(
                terms
                    .into_iter()
                    .map(|(id, coefficient)| (id, -factors[position] * coefficient)),
            );
        }
        for (constraint, terms) in pending {
            result.push(model.add_constraint(constraint, &terms)?);
        }
    }
    Ok(result)
}

struct RampRow {
    asset: String,
    year: i32,
    period: i32,
    start: i32,
    end: i32,
    up: f64,
    down: f64,
    duration: f64,
    capacity: AffineExpression,
    flow: Vec<(VariableId, f64)>,
}

pub fn add_ramping_without_commitment(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    aggregated: &[AffineExpression],
    compact: &[AffineExpression],
) -> Result<Vec<usize>, Box<dyn Error>> {
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut result = Vec::new();
    for (table, expression_table, expressions) in [
        (
            "cons_max_ramp_without_unit_commitment_aggregated_vintage_method",
            "expr_available_asset_units_aggregated_vintage_method",
            aggregated,
        ),
        (
            "cons_max_ramp_without_unit_commitment_compact_vintage_method",
            "expr_available_asset_units_compact_vintage_method",
            compact,
        ),
    ] {
        let query = format!(
            "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                    c.time_block_end, a.capacity, a.max_ramp_up, a.max_ramp_down,
                    e.id, p.profile_name,
                    (SELECT MIN(v.time_block_end - v.time_block_start + 1) FROM var_flow v
                      WHERE v.from_asset = c.asset AND v.milestone_year = c.milestone_year AND v.rep_period = c.rep_period)
             FROM {table} c LEFT JOIN asset a ON c.asset = a.asset
             LEFT JOIN {expression_table} e ON c.asset = e.asset AND c.milestone_year = e.milestone_year
             LEFT JOIN assets_profiles p ON c.asset = p.asset AND e.commission_year = p.commission_year AND p.profile_type = 'availability'
             ORDER BY c.id, e.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut pending: Vec<RampRow> = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let position = id
                .checked_sub(1)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n <= pending.len())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid {table} index {id}"),
                    )
                })?;
            let asset: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let period: i32 = row.get(3)?;
            let start: i32 = row.get(4)?;
            let end: i32 = row.get(5)?;
            let capacity: f64 = row.get(6)?;
            let available_id: i64 = row.get(9)?;
            let profile: Option<String> = row.get(10)?;
            let factor = capacity
                * profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)?;
            let available =
                &expressions[lookup(available_id, expressions.len(), expression_table)?];
            if position == pending.len() {
                let duration: i64 = row.get(11)?;
                pending.push(RampRow {
                    asset,
                    year,
                    period,
                    start,
                    end,
                    up: row.get(7)?,
                    down: row.get(8)?,
                    duration: duration as f64,
                    capacity: AffineExpression {
                        constant: 0.0,
                        terms: Vec::new(),
                    },
                    flow: Vec::new(),
                });
            }
            pending[position].capacity.constant += factor * available.constant;
            pending[position]
                .capacity
                .terms
                .extend(available.terms.iter().map(|&(v, c)| (v, factor * c)));
        }
        let flow_terms = highest_resolution_flow_terms(
            connection,
            table,
            "var_flow",
            flows,
            pending.len(),
            "from_asset",
            false,
        )?;
        for (row, terms) in pending.iter_mut().zip(flow_terms) {
            row.flow = terms;
        }
        for up in [true, false] {
            for (position, row) in pending.iter().enumerate() {
                if row.start == 1 {
                    result.push(model.add_constraint(
                        Constraint {
                            name: String::new(),
                            lower: 0.0,
                            upper: 0.0,
                        },
                        &[],
                    )?);
                    continue;
                }
                let previous = position
                    .checked_sub(1)
                    .and_then(|n| pending.get(n))
                    .filter(|previous| {
                        previous.asset == row.asset
                            && previous.year == row.year
                            && previous.period == row.period
                    })
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("missing previous ramp block for {}", row.asset),
                        )
                    })?;
                let factor = row.duration * if up { row.up } else { row.down };
                let mut terms = row.flow.clone();
                terms.extend(previous.flow.iter().map(|&(v, c)| (v, -c)));
                let sign = if up { -1.0 } else { 1.0 };
                terms.extend(
                    row.capacity
                        .terms
                        .iter()
                        .map(|&(v, c)| (v, sign * factor * c)),
                );
                let bound = -sign * factor * row.capacity.constant;
                let direction = if up { "up" } else { "down" };
                result.push(model.add_constraint(
                    Constraint {
                        name: format!(
                            "max_ramp_{direction}_without_unit_commitment[{},{},{},{}:{}]",
                            row.asset, row.year, row.period, row.start, row.end
                        ),
                        lower: if up { f64::NEG_INFINITY } else { bound },
                        upper: if up { bound } else { f64::INFINITY },
                    },
                    &terms,
                )?);
            }
        }
    }
    Ok(result)
}

struct CommitmentRampRow {
    asset: String,
    year: i32,
    period: i32,
    start: i32,
    end: i32,
    up: f64,
    down: f64,
    duration: f64,
    operating_point: f64,
    capacity: f64,
    flow: Vec<(VariableId, f64)>,
    units: Vec<VariableId>,
}

pub fn add_ramping_with_commitment(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    units_on: &[VariableId],
) -> Result<Vec<usize>, Box<dyn Error>> {
    let table = "cons_max_ramp_with_unit_commitment";
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut statement = connection.prepare(
        "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                c.time_block_end, a.capacity, a.min_operating_point, a.max_ramp_up, a.max_ramp_down,
                p.profile_name,
                (SELECT MIN(v.time_block_end - v.time_block_start + 1) FROM var_flow v
                  WHERE v.from_asset = c.asset AND v.milestone_year = c.milestone_year AND v.rep_period = c.rep_period)
         FROM cons_max_ramp_with_unit_commitment c LEFT JOIN asset a ON c.asset = a.asset
         LEFT JOIN assets_profiles p ON c.asset = p.asset AND c.milestone_year = p.commission_year AND p.profile_type = 'availability'
         ORDER BY c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid {table} index {id}"),
            )
            .into());
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let capacity: f64 = row.get(6)?;
        let profile: Option<String> = row.get(10)?;
        let duration: i64 = row.get(11)?;
        pending.push(CommitmentRampRow {
            asset,
            year,
            period,
            start,
            end,
            operating_point: row.get(7)?,
            up: row.get(8)?,
            down: row.get(9)?,
            duration: duration as f64,
            capacity: capacity
                * profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)?,
            flow: Vec::new(),
            units: Vec::new(),
        });
    }
    let flow_terms = highest_resolution_flow_terms(
        connection,
        table,
        "var_flow",
        flows,
        pending.len(),
        "from_asset",
        false,
    )?;
    for (row, terms) in pending.iter_mut().zip(flow_terms) {
        row.flow = terms;
    }
    let mut statement = connection.prepare(
        "SELECT c.id, u.id FROM cons_max_ramp_with_unit_commitment c JOIN var_units_on u
           ON c.asset = u.asset AND c.milestone_year = u.milestone_year AND c.rep_period = u.rep_period
           AND c.time_block_start <= u.time_block_end AND u.time_block_start <= c.time_block_end ORDER BY c.id, u.id"
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let row_id: i64 = row.get(0)?;
        let unit_id: i64 = row.get(1)?;
        let position = lookup(row_id, pending.len(), table)?;
        pending[position]
            .units
            .push(units_on[lookup(unit_id, units_on.len(), "var_units_on")?]);
    }
    let mut result = Vec::new();
    for kind in 0..4 {
        for (position, row) in pending.iter().enumerate() {
            if row.start == 1 {
                result.push(model.add_constraint(
                    Constraint {
                        name: String::new(),
                        lower: 0.0,
                        upper: 0.0,
                    },
                    &[],
                )?);
                continue;
            }
            let previous = position
                .checked_sub(1)
                .and_then(|n| pending.get(n))
                .filter(|previous| {
                    previous.asset == row.asset
                        && previous.year == row.year
                        && previous.period == row.period
                })
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("missing previous ramp block for {}", row.asset),
                    )
                })?;
            let mut terms = Vec::new();
            let mut add_above = |r: &CommitmentRampRow, sign: f64| {
                terms.extend(r.flow.iter().map(|&(v, c)| (v, sign * c)));
                terms.extend(
                    r.units
                        .iter()
                        .map(|&v| (v, -sign * r.capacity * r.operating_point)),
                );
            };
            if kind != 3 {
                add_above(row, 1.0);
            }
            if kind == 0 || kind == 1 {
                add_above(previous, -1.0);
            }
            if kind == 3 {
                add_above(previous, 1.0);
            }
            let name =
                match kind {
                    0 => {
                        terms.extend(
                            row.units
                                .iter()
                                .map(|&v| (v, -row.up * row.duration * row.capacity)),
                        );
                        "max_ramp_up_with_unit_commitment"
                    }
                    1 => {
                        terms.extend(
                            previous
                                .units
                                .iter()
                                .map(|&v| (v, row.down * row.duration * row.capacity)),
                        );
                        "max_ramp_down_with_unit_commitment"
                    }
                    2 => {
                        let ramp = (row.up * row.duration).min(1.0 - row.operating_point);
                        terms.extend(row.units.iter().map(|&v| (v, -row.capacity * ramp)));
                        terms.extend(
                            previous
                                .units
                                .iter()
                                .map(|&v| (v, -row.capacity * (1.0 - row.operating_point - ramp))),
                        );
                        "max_output_flow_during_start_up"
                    }
                    _ => {
                        let ramp = (row.down * row.duration).min(1.0 - row.operating_point);
                        terms.extend(
                            previous
                                .units
                                .iter()
                                .map(|&v| (v, -previous.capacity * ramp)),
                        );
                        terms.extend(row.units.iter().map(|&v| {
                            (v, -previous.capacity * (1.0 - row.operating_point - ramp))
                        }));
                        "max_output_flow_during_shut_down"
                    }
                };
            result.push(model.add_constraint(
                Constraint {
                    name: format!(
                        "{name}[{},{},{},{}:{}]",
                        row.asset, row.year, row.period, row.start, row.end
                    ),
                    lower: if kind == 1 { 0.0 } else { f64::NEG_INFINITY },
                    upper: if kind == 1 { f64::INFINITY } else { 0.0 },
                },
                &terms,
            )?);
        }
    }
    Ok(result)
}
