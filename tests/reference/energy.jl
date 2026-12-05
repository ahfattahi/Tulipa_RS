using TulipaEnergyModel, DuckDB, JuMP, Test
import MathOptInterface as MOI
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "energy.sql"), String))
model = Model()
@variable(model, flows[1:3])
variable = TEM.TulipaVariable(connection, "var_flow")
variable.container = flows
TEM._create_group_table_if_not_exist!(
    connection, "var_flow", "t_grouped_var_flow_match_on_from_asset",
    [:from_asset, :milestone_year, :rep_period], [:id, :time_block_start, :time_block_end];
    rename_columns = Dict(:from_asset => :asset),
)
constraints = Dict(name => TEM.TulipaConstraint(connection, "cons_$name")
    for name in (:max_energy_inter_period, :min_energy_inter_period))
for cons in values(constraints)
    TEM.add_expression_terms_inter_period_constraints!(connection, cons, variable, [Dict{Int,Float64}() for _ in 1:2])
end
profiles = TEM.ProfileLookup(
    Dict{Tuple{String,Int32,Int32},TEM.ProfileWithRollingHorizon}(),
    Dict(("max-a", Int32(2030), Int32(1)) => [0.5, 1.5]),
)
TEM.add_energy_constraints!(connection, model, constraints, profiles)
max_rows = constraint_object.(model[:max_energy_inter_period])
min_rows = constraint_object.(model[:min_energy_inter_period])
@test [row.set for row in max_rows] == [MOI.LessThan(200.0), MOI.LessThan(30.0)]
@test [row.set for row in min_rows] == [MOI.GreaterThan(40.0), MOI.GreaterThan(10.0)]
@test [coefficient(max_rows[1].func, flow) for flow in flows] == [1.5, 1.25, 0.0]
@test [coefficient(max_rows[2].func, flow) for flow in flows] == [0.0, 0.0, 2.0]
@test [coefficient(min_rows[1].func, flow) for flow in flows] == [1.5, 1.25, 0.0]
println("Inter-period energy constraints match the Rust reference")
