using TulipaEnergyModel, DuckDB, JuMP

const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(
    connection,
    """
    CREATE TABLE cons_balance_conversion (
        id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER,
        time_block_start INTEGER, time_block_end INTEGER
    );
    INSERT INTO cons_balance_conversion VALUES (1, 'electrolyzer', 2030, 1, 2, 3);
    CREATE TABLE asset_commission (
        asset VARCHAR, commission_year INTEGER, conversion_efficiency DOUBLE
    );
    INSERT INTO asset_commission VALUES ('electrolyzer', 2030, 0.8);
    """,
)

model = Model()
@variable(model, x)
@variable(model, y)
cons = TEM.TulipaConstraint(connection, "cons_balance_conversion")
cons.expressions[:incoming] = JuMP.AbstractJuMPScalar[@expression(model, 2 * x + 2.0)]
cons.expressions[:outgoing] = JuMP.AbstractJuMPScalar[@expression(model, y + 0.6)]
TEM.add_conversion_constraints!(connection, model, Dict(:balance_conversion => cons))

constraint = model[:balance_conversion][1]
@assert normalized_coefficient(constraint, x) == 1.6
@assert normalized_coefficient(constraint, y) == -1.0
@assert normalized_rhs(constraint) == -1.0
@assert name(constraint) == "conversion_balance[electrolyzer,2030,1,2:3]"
println("Upstream conversion constraint matches the Rust reference fixture")

connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE cons_balance_conversion (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
    INSERT INTO cons_balance_conversion VALUES (1, 'converter', 2030, 1, 1, 3), (2, 'converter', 2030, 1, 4, 6);
    CREATE TABLE asset_commission (asset VARCHAR, commission_year INTEGER, conversion_efficiency DOUBLE);
    INSERT INTO asset_commission VALUES ('converter', 2030, 0.8);
    CREATE TABLE asset (asset VARCHAR, type VARCHAR);
    INSERT INTO asset VALUES ('converter', 'conversion');
    CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, resolution DOUBLE);
    INSERT INTO rep_periods_data VALUES (2030, 1, 0.5);
    CREATE TABLE var_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, capacity_coefficient DOUBLE, conversion_coefficient DOUBLE, storage_coefficient DOUBLE);
    INSERT INTO var_flow VALUES
      (1, 'in1', 'converter', 2030, 1, 1, 2, 1, 0.5, 1),
      (2, 'in2', 'converter', 2030, 1, 3, 6, 1, 2.0, 1),
      (3, 'converter', 'out1', 2030, 1, 1, 4, 1, 0.25, 1),
      (4, 'converter', 'out2', 2030, 1, 5, 6, 1, 1.5, 1);
""")
model = Model()
@variable(model, flows[1:4])
variable = TEM.TulipaVariable(connection, "var_flow")
variable.container = flows
cons = TEM.TulipaConstraint(connection, "cons_balance_conversion")
workspace = [Dict{Int,Float64}() for _ in 1:6]
TEM.add_expression_terms_rep_period_constraints!(
    connection, cons, variable, workspace; use_highest_resolution = false, multiply_by_duration = true,
)
TEM.add_conversion_constraints!(connection, model, Dict(:balance_conversion => cons))
rows = model[:balance_conversion]
for (i, j, expected) in [(1, 1, 0.4), (1, 2, 0.8), (2, 2, 2.4), (1, 3, -0.375), (2, 3, -0.125), (2, 4, -1.5)]
    @assert isapprox(normalized_coefficient(rows[i], flows[j]), expected; atol = 1e-12)
end
println("Upstream conversion flow intersections match the Rust reference fixture")
