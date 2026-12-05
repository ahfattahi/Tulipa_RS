//! Port of upstream `test/test-objective-discounting-factors.jl`.

use std::path::PathBuf;

use duckdb::Connection;
use tulipa_energy_model::create_model::compile_model;
use tulipa_energy_model::io::read_csv_folder;

// --- InvestmentDiscountingSetup ---------------------------------------------

fn annualized_investment_cost(
    investment_cost: f64,
    technology_discount_rate: f64,
    economic_lifetime: i64,
) -> f64 {
    if technology_discount_rate == 0.0 {
        return investment_cost / economic_lifetime as f64;
    }
    technology_discount_rate
        / (1.0 - 1.0 / (1.0 + technology_discount_rate).powf(economic_lifetime as f64))
        * investment_cost
}

fn salvage_value(
    investment_cost: f64,
    technology_discount_rate: f64,
    economic_lifetime: i64,
    milestone_year: i64,
    last_year: i64,
) -> f64 {
    if milestone_year + economic_lifetime <= last_year + 1 {
        return 0.0;
    }
    annualized_investment_cost(investment_cost, technology_discount_rate, economic_lifetime)
        * ((last_year + 1)..=(milestone_year + economic_lifetime - 1))
            .map(|year| 1.0 / (1.0 + technology_discount_rate).powf((year - milestone_year) as f64))
            .sum::<f64>()
}

fn investment_discounting_factor(
    investment_cost: f64,
    technology_discount_rate: f64,
    economic_lifetime: i64,
    milestone_year: i64,
    last_year: i64,
    social_discount_rate: f64,
    discount_year: i64,
) -> f64 {
    if investment_cost == 0.0 {
        return 0.0;
    }
    let salvage = salvage_value(
        investment_cost,
        technology_discount_rate,
        economic_lifetime,
        milestone_year,
        last_year,
    );
    1.0 / (1.0 + social_discount_rate).powf((milestone_year - discount_year) as f64)
        * (1.0 + technology_discount_rate - salvage / investment_cost)
}

// --- helpers ------------------------------------------------------------------

/// Julia's default `isapprox` (rtol = sqrt(eps), atol = 0).
fn isapprox(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= f64::EPSILON.sqrt() * a.abs().max(b.abs())
}

/// `_read_csv_folder(connection, joinpath(INPUT_FOLDER, case))`
fn read_case(case: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder(
        &connection,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(case),
    )
    .unwrap();
    connection
}

fn last_year(connection: &Connection) -> i64 {
    connection
        .query_row(
            "SELECT MAX(milestone_year) AS last_year FROM rep_periods_data",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[derive(Debug)]
struct Row {
    milestone_year: i64,
    investment_cost: f64,
    annualized_cost: f64,
    salvage_value: f64,
    investment_year_discount: f64,
    discounting_factor: f64,
    technology_discount_rate: f64,
    economic_lifetime: i64,
}

fn objective_rows(connection: &Connection) -> Vec<Row> {
    let mut statement = connection
        .prepare(
            "SELECT
                o.milestone_year,
                o.investment_cost,
                o.annualized_cost,
                o.salvage_value,
                o.investment_year_discount,
                o.weight_for_asset_investment_discount AS discounting_factor,
                a.discount_rate AS technology_discount_rate,
                a.economic_lifetime
            FROM t_objective_assets AS o
            JOIN asset AS a ON a.asset = o.asset
            WHERE o.investment_cost > 0",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(Row {
                milestone_year: row.get(0)?,
                investment_cost: row.get(1)?,
                annualized_cost: row.get(2)?,
                salvage_value: row.get(3)?,
                investment_year_discount: row.get(4)?,
                discounting_factor: row.get(5)?,
                technology_discount_rate: row.get(6)?,
                economic_lifetime: row.get(7)?,
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

struct InvestmentFactors {
    social_discount_rate: f64,
    discount_year: i64,
    last_year: i64,
    rows: Vec<Row>,
}

fn investment_factors(case: &str) -> InvestmentFactors {
    let connection = read_case(case);
    compile_model(&connection).unwrap();
    let (social_discount_rate, discount_year) = connection
        .query_row(
            "SELECT discount_rate AS social_discount_rate, discount_year FROM model_parameters",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    InvestmentFactors {
        social_discount_rate,
        discount_year,
        last_year: last_year(&connection),
        rows: objective_rows(&connection),
    }
}

#[test]
fn test_investment_discounting() {
    let single = investment_factors("Tiny");
    assert!(!single.rows.is_empty());
    for row in &single.rows {
        assert!(isapprox(
            row.annualized_cost,
            annualized_investment_cost(
                row.investment_cost,
                row.technology_discount_rate,
                row.economic_lifetime,
            )
        ));
        assert_eq!(row.salvage_value, 0.0);
        assert!(isapprox(
            row.discounting_factor,
            investment_discounting_factor(
                row.investment_cost,
                row.technology_discount_rate,
                row.economic_lifetime,
                row.milestone_year,
                single.last_year,
                single.social_discount_rate,
                single.discount_year,
            )
        ));
        assert!(isapprox(
            row.discounting_factor,
            1.0 / (1.0 + single.social_discount_rate)
                .powf((row.milestone_year - single.discount_year) as f64)
                * (1.0 + row.technology_discount_rate)
        ));
    }

    let multi = investment_factors("Multi-year Investments");
    assert!(!multi.rows.is_empty());
    for row in &multi.rows {
        assert!(isapprox(
            row.annualized_cost,
            annualized_investment_cost(
                row.investment_cost,
                row.technology_discount_rate,
                row.economic_lifetime,
            )
        ));
        assert!(isapprox(
            row.salvage_value,
            salvage_value(
                row.investment_cost,
                row.technology_discount_rate,
                row.economic_lifetime,
                row.milestone_year,
                multi.last_year,
            )
        ));
        assert!(isapprox(
            row.discounting_factor,
            investment_discounting_factor(
                row.investment_cost,
                row.technology_discount_rate,
                row.economic_lifetime,
                row.milestone_year,
                multi.last_year,
                multi.social_discount_rate,
                multi.discount_year,
            )
        ));
    }
}

#[test]
fn zero_discount_annualized_cost_is_investment_cost_over_lifetime() {
    let connection = read_case("Tiny");

    // With a zero technology-specific discount rate, the CRF annualized cost reduces
    // to a straight-line split of the investment cost over the economic lifetime.
    connection
        .execute_batch("UPDATE asset SET discount_rate = 0, economic_lifetime = 5")
        .unwrap();
    compile_model(&connection).unwrap();

    let rows = objective_rows(&connection);
    assert!(!rows.is_empty());
    for row in &rows {
        assert_eq!(
            row.annualized_cost,
            row.investment_cost / row.economic_lifetime as f64
        );
    }
}

#[test]
fn single_year_investment_uses_the_same_formula_as_multi_year() {
    let connection = read_case("Tiny");

    // Tiny is a single-year horizon
    connection
        .execute_batch("UPDATE asset SET economic_lifetime = 10")
        .unwrap();
    compile_model(&connection).unwrap();

    let last_year = last_year(&connection);
    let rows = objective_rows(&connection);
    assert!(!rows.is_empty());
    for row in &rows {
        // The lifetime extends beyond the single-year horizon, so salvage is active,
        // yet the discounting factor still reduces to a single annualized payment
        assert!(isapprox(
            row.salvage_value,
            salvage_value(
                row.investment_cost,
                row.technology_discount_rate,
                row.economic_lifetime,
                row.milestone_year,
                last_year,
            )
        ));
        assert!(isapprox(
            row.discounting_factor,
            row.investment_year_discount * row.annualized_cost / row.investment_cost
        ));
    }
}
