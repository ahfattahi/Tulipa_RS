using TulipaEnergyModel, DuckDB, JuMP

const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(
    connection,
    """
    CREATE TABLE var_flow (
        id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER,
        rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER
    );
    INSERT INTO var_flow VALUES
        (2, 'compact', 'sink', 2030, 1, 1, 2),
        (1, 'source', 'sink', 2030, 1, 1, 2),
        (3, 'transport', 'sink', 2030, 1, 1, 2);
    CREATE TABLE flow (from_asset VARCHAR, to_asset VARCHAR, is_transport BOOLEAN);
    INSERT INTO flow VALUES
        ('source', 'sink', false), ('compact', 'sink', false),
        ('transport', 'sink', true);
    CREATE TABLE asset (asset VARCHAR, vintage_method VARCHAR);
    INSERT INTO asset VALUES
        ('source', 'aggregated'), ('compact', 'compact_efficiencies'),
        ('transport', 'aggregated');
    """,
)

model = Model()
variables = Dict(:flow => TEM.TulipaVariable(connection, "var_flow"))
TEM.add_flow_variables!(connection, model, variables)
flow = variables[:flow].container
@assert name(flow[1]) == "flow[(source,sink),2030,1,1:2]"
@assert lower_bound(flow[1]) == 0.0
@assert !has_lower_bound(flow[2])
@assert !has_lower_bound(flow[3])
println("Upstream flow variables match the Rust reference fixture")

DuckDB.query(connection, """
    CREATE TABLE var_vintage_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR,
        milestone_year INTEGER, commission_year INTEGER, rep_period INTEGER,
        time_block_start INTEGER, time_block_end INTEGER);
    INSERT INTO var_vintage_flow VALUES
        (2, 'transport', 'sink', 2030, 2025, 1, 1, 2),
        (1, 'source', 'sink', 2030, 2020, 1, 1, 2);
""")
variables[:vintage_flow] = TEM.TulipaVariable(connection, "var_vintage_flow")
TEM.add_vintage_flow_variables!(connection, model, variables)
vintage = variables[:vintage_flow].container
@assert name(vintage[1]) == "vintage_flow[(source,sink),2030,2020,1,1:2]"
@assert lower_bound(vintage[1]) == 0.0
@assert !has_lower_bound(vintage[2])
println("Upstream vintage flow variables match the Rust reference fixture")
