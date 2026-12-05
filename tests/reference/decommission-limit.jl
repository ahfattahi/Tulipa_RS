using TulipaEnergyModel, DuckDB, JuMP, Test
import MathOptInterface as MOI
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "decommission-limit.sql"), String))
model = Model()
@variable(model, investment)
@variable(model, decommission)
expressions = [AffExpr(4.0, investment => 1.0, decommission => -1.0),
               AffExpr(3.0, decommission => -1.0)]
name = :limit_decommission_compact_vintage_method
constraints = Dict(name => TEM.TulipaConstraint(connection, "cons_$name"))
TEM.add_limit_decommission_compact_method_constraints!(connection, model, expressions, constraints)
rows = constraint_object.(model[name])
@test [r.set for r in rows] == [MOI.GreaterThan(-4.0), MOI.GreaterThan(-3.0)]
@test [coefficient(rows[1].func, v) for v in [investment, decommission]] == [1, -1]
@test [coefficient(rows[2].func, v) for v in [investment, decommission]] == [0, -1]
println("Compact decommission limits match the Rust reference")
