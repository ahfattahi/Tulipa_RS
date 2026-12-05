using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "multi-year.sql"), String))
model = Model()
@variable(model, ai[1:4])
@variable(model, ad[1:3])
@variable(model, ei[1:1])
@variable(model, ed[1:1])
@variable(model, fi[1:2])
@variable(model, fd[1:1])
variables = Dict{Symbol,TEM.TulipaVariable}()
for (name, container) in ((:assets_investment, ai), (:assets_decommission, ad),
        (:assets_investment_energy, ei), (:assets_decommission_energy, ed),
        (:flows_investment, fi), (:flows_decommission, fd))
    local variable = TEM.TulipaVariable(connection, "var_$name")
    variable.container = container
    variables[name] = variable
end
expressions = Dict{Symbol,TEM.TulipaExpression}()
TEM.create_multi_year_expressions!(connection, model, variables, expressions)
function find_expr(family, key, asset, year)
    row = only(DuckDB.query(connection, "SELECT id FROM expr_$family WHERE asset = '$asset' AND milestone_year = $year"))
    return expressions[Symbol(family)].expressions[key][row.id]
end
agg = "available_asset_units_aggregated_vintage_method"
compact = "available_asset_units_compact_vintage_method"
energy = "available_energy_units_aggregated_vintage_method"
function check(expr, constant, variables, expected)
    @test expr.constant == constant
    @test [coefficient(expr, v) for v in variables] == expected
end
check(find_expr(agg, :assets, "a", 2030), 10, [ai; ad], [1, 0, 0, 0, -1, 0, 0])
check(find_expr(agg, :assets, "a", 2040), 8, [ai; ad], [0, 1, 0, 0, -1, -1, 0])
check(find_expr(compact, :assets, "c", 2030), 4, [ai; ad], [0, 0, 1, 0, 0, 0, -1])
check(find_expr(compact, :assets, "c", 2040), 3, [ai; ad], [0, 0, 0, 0, 0, 0, -1])
check(find_expr(energy, :energy, "s", 2030), 7, [ei; ed], [1, -1])
family = :available_flow_units_aggregated_vintage_method
id = only(DuckDB.query(connection, "SELECT id FROM expr_$family WHERE milestone_year = 2040")).id
check(expressions[family].expressions[:export][id], 4, [fi; fd], [0, 1, -1])
check(expressions[family].expressions[:import][id], 5, [fi; fd], [0, 1, -1])
for (method, expected) in (
    ("optimize_storage_capacity", [0, 0, 0, 0, 4, -4]),
    ("use_fixed_energy_to_power_ratio", [0, 0, 0, 6, 0, 0]),
    ("none", [0, 0, 0, 0, 0, 0]),
)
    DuckDB.execute(connection, "UPDATE asset SET storage_method_energy = ? WHERE asset = 's'", [method])
    TEM.add_storage_expressions!(connection, model, expressions)
    expr = only(expressions[:available_energy_capacity_aggregated_vintage_method].expressions[:energy_capacity])
    check(expr, 28, [ai; ei; ed], expected)
end
constraints = Dict(name => TEM.TulipaConstraint(connection, "cons_$name")
    for name in (:max_available_asset_units, :min_available_asset_units))
TEM.add_available_asset_units_constraints!(connection, model, expressions, constraints)
max_row = constraint_object(model[:max_available_asset_units][1])
min_row = constraint_object(model[:min_available_asset_units][1])
@test [coefficient(max_row.func, v) for v in [ai; ad]] == [0, 1, 0, 0, -1, -1, 0]
@test [coefficient(min_row.func, v) for v in [ai; ad]] == [0, 0, 1, 0, 0, 0, -1]
@test max_row.set.upper == 12
@test min_row.set.lower == -2
group_constraints = Dict(:group_investment => TEM.TulipaConstraint(connection, "cons_group_investment"))
TEM.add_investment_group_constraints!(connection, model, variables, expressions, group_constraints)
groups = constraint_object.(model[:investment_group])
@test [coefficient(groups[1].func, v) for v in [ai; ad]] == [2, 0, -3, 0, 0, 0, 0]
@test [coefficient(groups[2].func, v) for v in [ai; ad]] == [0.5, 0, 2, 1, -0.5, 0, -2]
@test groups[1].set.value == 9
@test groups[2].set.upper == 12
@variable(model, flows[1:1])
flow_variable = TEM.TulipaVariable(connection, "var_flow")
flow_variable.container = flows
variables[:flow] = flow_variable
transport_name = :transport_flow_limit_aggregated_vintage_method
transport_constraints = Dict(transport_name => TEM.TulipaConstraint(connection, "cons_$transport_name"))
profiles = TEM.ProfileLookup(
    Dict(("avail", Int32(2030), Int32(1)) => TEM.ProfileWithRollingHorizon([0.5, 1.5])),
    Dict{Tuple{String,Int32,Int32},Vector{Float64}}(),
)
TEM.add_capacity_limits_transport_flows!(connection, model, variables, expressions, transport_constraints, profiles)
upper = constraint_object(model[:max_transport_flow_limit_aggregated_vintage_method][1])
lower = constraint_object(model[:min_transport_flow_limit_aggregated_vintage_method][1])
@test [coefficient(upper.func, v) for v in [flows; fi; fd]] == [1, -10, 0, 10]
@test [coefficient(lower.func, v) for v in [flows; fi; fd]] == [1, 10, 0, -10]
@test upper.set.upper == 20
@test lower.set.lower == -30
DuckDB.query(connection, "CREATE TABLE obj_breakdown (name VARCHAR, value DOUBLE)")
objective = AffExpr(0.0)
TEM._add_assets_fixed_cost_aggregated_vintage_method!(connection, model, expressions, objective)
TEM._add_assets_fixed_cost_compact_vintage_method!(connection, model, expressions, objective)
TEM._add_storage_assets_energy_fixed_cost!(connection, model, expressions, objective)
TEM._add_flows_fixed_cost!(connection, model, expressions, objective)
@test objective.constant ≈ 346.0
@test [coefficient(objective, v) for v in [ai; ad; ei; ed; fi; fd]] ≈ [10, 7.5, 4, 7.5, -17.5, -7.5, -6, 12, -12, 8, 5, -13]
println("Multi-year availability matches the Rust reference")
