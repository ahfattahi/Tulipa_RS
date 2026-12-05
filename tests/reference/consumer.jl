using TulipaEnergyModel, DuckDB, JuMP, Test
import MathOptInterface as MOI

const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE cons_balance_consumer (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
    INSERT INTO cons_balance_consumer VALUES
      (1, 'a', 2030, 1, 1, 2), (2, 'b', 2030, 1, 1, 2),
      (3, 'c', 2030, 1, 1, 2), (4, 'loop', 2030, 1, 1, 2);
    CREATE TABLE asset (asset VARCHAR, type VARCHAR, consumer_balance_sense VARCHAR);
    INSERT INTO asset VALUES ('a', 'consumer', '=='), ('b', 'consumer', '>='), ('c', 'consumer', '<='), ('loop', 'consumer', '==');
    CREATE TABLE asset_milestone (asset VARCHAR, milestone_year INTEGER, peak_demand DOUBLE);
    INSERT INTO asset_milestone VALUES ('a', 2030, 20), ('b', 2030, 5), ('c', 2030, 6), ('loop', 2030, 4);
    CREATE TABLE assets_profiles (asset VARCHAR, commission_year INTEGER, profile_type VARCHAR, profile_name VARCHAR);
    INSERT INTO assets_profiles VALUES ('a', 2030, 'demand', 'pa'), ('loop', 2030, 'demand', 'pa');
    CREATE TABLE var_flow (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
    INSERT INTO var_flow VALUES
      (1, 'source', 'a', 2030, 1, 1, 1), (2, 'c', 'sink', 2030, 1, 2, 2),
      (3, 'loop', 'loop', 2030, 1, 1, 2);
""")
model = Model()
@variable(model, flows[1:3])
variable = TEM.TulipaVariable(connection, "var_flow")
variable.container = flows
cons = TEM.TulipaConstraint(connection, "cons_balance_consumer")
cons.expressions[:incoming] = [AffExpr(0.0, flows[1] => 1.0), AffExpr(0.0), AffExpr(0.0), AffExpr(0.0, flows[3] => 1.0)]
cons.expressions[:outgoing] = [AffExpr(0.0), AffExpr(0.0), AffExpr(0.0, flows[2] => 1.0), AffExpr(0.0, flows[3] => 1.0)]
profiles = TEM.ProfileLookup(
    Dict(("pa", Int32(2030), Int32(1)) => TEM.ProfileWithRollingHorizon([0.5, 1.5])),
    Dict{Tuple{String,Int32,Int32},Vector{Float64}}(),
)
TEM.add_consumer_constraints!(connection, model, Dict(:flow => variable), Dict(:balance_consumer => cons), profiles)
rows = constraint_object.(model[:balance_consumer])
@test rows[1].set == MOI.EqualTo(20.0)
@test rows[2].set == MOI.GreaterThan(5.0)
@test rows[3].set == MOI.LessThan(6.0)
@test rows[4].set == MOI.EqualTo(0.0)
@test coefficient(rows[1].func, flows[1]) == 1.0
@test coefficient(rows[3].func, flows[2]) == -1.0
@test coefficient(rows[4].func, flows[3]) == -4.0
println("Consumer balance reference passed")
