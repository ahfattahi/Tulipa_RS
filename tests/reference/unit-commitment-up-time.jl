using TulipaEnergyModel, DuckDB, JuMP, Test
import MathOptInterface as MOI
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "unit-commitment-up-time.sql"), String))
model = Model()
@variable(model, units[1:6])
@variable(model, startup[1:6])
variables = Dict{Symbol,TEM.TulipaVariable}()
for (name, container) in ((:units_on, units), (:start_up, startup))
    variable = TEM.TulipaVariable(connection, "var_$name")
    variable.container = container
    variables[name] = variable
end
constraints = Dict(name => TEM.TulipaConstraint(connection, "cons_$name") for name in (:minimum_up_time, :maximum_up_time))
TEM.add_minimum_up_time_constraints!(connection, model, variables, Dict(), constraints)
TEM.add_maximum_up_time_constraints!(connection, model, variables, Dict(), constraints)
min_rows = constraint_object.(model[:minimum_up_time])
max_rows = constraint_object.(model[:maximum_up_time])
@test [coefficient(min_rows[3].func, v) for v in [units; startup]] == [0, 0, -1, 0, 0, 0, 0, 1, 1, 0, 0, 0]
@test [coefficient(max_rows[4].func, v) for v in [units; startup]] == [0, 0, 0, 1, 0, 0, 0, -1, -1, -1, 0, 0]
@test [coefficient(min_rows[5].func, v) for v in [units; startup]] == [0, 0, 0, 0, -1, 0, 0, 0, 0, 0, 1, 0]
@test all(row.set == MOI.LessThan(0.0) for row in [min_rows; max_rows])
@variable(model, shutdown[1:6])
@variable(model, investment[1:2])
variable = TEM.TulipaVariable(connection, "var_shut_down")
variable.container = shutdown
variables[:shut_down] = variable
expressions = Dict{Symbol,TEM.TulipaExpression}()
for (kind, values) in (
    (:aggregated, [AffExpr(2.0, investment[1] => 1.0)]),
    (:compact, [AffExpr(1.0, investment[1] => 1.0), AffExpr(3.0, investment[2] => -1.0)]),
)
    name = Symbol("available_asset_units_$(kind)_vintage_method")
    expressions[name] = TEM.TulipaExpression(connection, "expr_$name")
    expressions[name].expressions[:assets] = values
end
for kind in (:aggregated, :compact)
    name = Symbol("minimum_down_time_$(kind)_vintage_method")
    constraints[name] = TEM.TulipaConstraint(connection, "cons_$name")
end
TEM.add_minimum_down_time_constraints!(connection, model, variables, expressions, constraints)
agg = constraint_object(model[:minimum_down_time_aggregated_vintage_method][3])
compact = constraint_object(model[:minimum_down_time_compact_vintage_method][2])
@test agg.set == MOI.LessThan(2.0)
@test compact.set == MOI.LessThan(4.0)
@test [coefficient(agg.func, v) for v in [units; shutdown; investment]] == [0,0,1,0,0,0,0,1,1,0,0,0,-1,0]
@test [coefficient(compact.func, v) for v in [units; shutdown; investment]] == [0,0,0,0,0,1,0,0,0,0,1,1,-1,1]
println("Unit commitment up-time constraints match the Rust reference")
