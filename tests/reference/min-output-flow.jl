using TulipaEnergyModel, DuckDB, JuMP, Test
import MathOptInterface as MOI
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "min-output-flow.sql"), String))
model = Model()
@variable(model, flows[1:4])
@variable(model, investment[1:2])
expressions = Dict{Symbol,TEM.TulipaExpression}()
for (kind, values) in (
    (:aggregated, [AffExpr(2.0, investment[1] => 1.0)]),
    (:compact, [AffExpr(1.0, investment[1] => 1.0), AffExpr(3.0, investment[2] => -1.0)]),
)
    name = Symbol("available_asset_units_$(kind)_vintage_method")
    expressions[name] = TEM.TulipaExpression(connection, "expr_$name")
    expressions[name].expressions[:assets] = values
end
constraints = Dict{Symbol,TEM.TulipaConstraint}()
for (kind, flow_expr) in (
    (:aggregated, AffExpr(0.0, flows[1] => 1.0, flows[3] => 2.0)),
    (:compact, AffExpr(0.0, flows[4] => 1.0)),
)
    name = Symbol("min_output_flow_without_unit_commitment_$(kind)_vintage_method")
    constraints[name] = TEM.TulipaConstraint(connection, "cons_$name")
    constraints[name].expressions[:outgoing] = [flow_expr]
end
TEM.add_min_output_flow_without_unit_commitment_constraints!(connection, model, expressions, constraints)
agg = constraint_object(only(model[:min_output_flow_without_unit_commitment_aggregated_vintage_method]))
compact = constraint_object(only(model[:min_output_flow_without_unit_commitment_compact_vintage_method]))
@test agg.set == MOI.GreaterThan(80.0)
@test compact.set == MOI.GreaterThan(100.0)
@test [coefficient(agg.func, v) for v in [flows; investment]] == [1, 0, 2, 0, -40, 0]
@test [coefficient(compact.func, v) for v in [flows; investment]] == [0, 0, 0, 1, -25, 25]
println("Minimum output flow constraints match the Rust reference")
