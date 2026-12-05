# Snapshots the input databases built by the upstream tests
# test/test-constraint-storage-balance.jl, test/test-constraint-storage-min-max-level.jl
# and test/test-inflows.jl (TulipaBuilder + TulipaClustering, i.e. everything that
# happens before `populate_with_defaults!`) as SQL scripts for the Rust ports.
#
# Usage: julia --project=<env with TulipaEnergyModel, TulipaBuilder 0.3, TulipaClustering 0.6, DuckDB>
#        tests\reference\storage-balance-min-max-inflows-inputs.jl tests\fixtures\upstream-storage-tests
using DuckDB: DuckDB, DBInterface
using DataFrames: DataFrame
using TulipaEnergyModel: TulipaEnergyModel as TEM
using TulipaBuilder: TulipaBuilder as TB
using TulipaClustering: TulipaClustering as TC

length(ARGS) == 1 || error("Usage: storage-balance-min-max-inflows-inputs.jl <output directory>")
const OUTPUT = ARGS[1]
mkpath(OUTPUT)

create_connection(tulipa) = TB.create_connection(tulipa, TEM.schema)

sql_value(::Missing) = "NULL"
sql_value(value::AbstractString) = "'" * replace(value, "'" => "''") * "'"
sql_value(value::Bool) = value ? "TRUE" : "FALSE"
sql_value(value::Integer) = string(value)
function sql_value(value::AbstractFloat)
    isfinite(value) || return "'$(value > 0 ? "inf" : isnan(value) ? "nan" : "-inf")'::DOUBLE"
    text = repr(Float64(value))
    return occursin('e', text) ? text : text * "e0"
end
sql_value(value) = error("unsupported value $(repr(value)) of type $(typeof(value))")

function dump_sql(connection, name)
    isempty(collect(DuckDB.query(connection, "FROM duckdb_views() WHERE NOT internal"))) ||
        error("views are not supported")
    open(joinpath(OUTPUT, "$name.sql"), "w") do io
        for table in DuckDB.query(
            connection,
            "SELECT table_name, sql FROM duckdb_tables() ORDER BY table_name",
        )
            println(io, table.sql)
            rows = collect(DuckDB.query(connection, "FROM \"$(table.table_name)\""))
            for row in rows
                values = join((sql_value(row[column]) for column in keys(row)), ", ")
                println(io, "INSERT INTO \"$(table.table_name)\" VALUES ($values);")
            end
        end
    end
end

# --- test-constraint-storage-balance.jl (StorageSetup) ---
struct StorageConfig
    inflows::Float64
    use_inter_period_constraints::Bool
    initial_units::Float64
    initial_storage_units::Float64
    charging_efficiency::Float64
    discharging_efficiency::Float64
    initial_storage_level::Float64
    capacity::Float64
    capacity_storage_energy::Float64
end

const STORAGE_CONFIGS = Dict{String,StorageConfig}(
    "seasonal_storage" => StorageConfig(10.0, true, 1.0, 1.0, 0.85, 0.8, 0.5, 1.0, 168.0),
    "non_seasonal_storage" => StorageConfig(3.5, false, 1.0, 1.0, 0.9, 0.95, 0.25, 1.0, 4.0),
)

function create_storage_balance_problem(;
    inflows_profile::Dict{Tuple{String,Int,Int},Vector{Float64}},
    num_timesteps::Int,
    num_rps::Int,
)
    tulipa = TB.TulipaData()
    TB.add_asset!(tulipa, "generator", :producer)
    TB.add_asset!(tulipa, "consumer", :consumer)
    TB.add_flow!(tulipa, "generator", "consumer")
    for (storage_name, config) in STORAGE_CONFIGS
        TB.add_asset!(
            tulipa,
            storage_name,
            :storage;
            storage_inflows = config.inflows,
            use_inter_period_constraints = config.use_inter_period_constraints,
            initial_units = config.initial_units,
            initial_storage_units = config.initial_storage_units,
            storage_charging_efficiency = config.charging_efficiency,
            storage_discharging_efficiency = config.discharging_efficiency,
            initial_storage_level = config.initial_storage_level,
            capacity = config.capacity,
            capacity_storage_energy = config.capacity_storage_energy,
        )
        TB.add_flow!(tulipa, "consumer", storage_name)
        TB.add_flow!(tulipa, storage_name, "consumer")
        for ((asset, milestone_year, scenario), values) in inflows_profile
            if asset == storage_name
                TB.attach_profile!(
                    tulipa,
                    storage_name,
                    :inflows,
                    milestone_year,
                    values;
                    scenario = scenario,
                )
            end
        end
    end
    connection = create_connection(tulipa)
    layout = TC.ProfilesTableLayout(; year = :milestone_year, cols_to_crossby = [:scenario])
    TC.cluster!(
        connection,
        num_timesteps,
        num_rps;
        method = :convex_hull,
        weight_type = :convex,
        tol = 1e-6,
        weight_fitting_kwargs = Dict(:learning_rate => 0.001, :niters => 1000),
        layout = layout,
    )
    return connection
end

dump_sql(
    create_storage_balance_problem(;
        inflows_profile = Dict(("non_seasonal_storage", 2030, 1) => [1.0, 5.5, 10.0, 2.5]),
        num_timesteps = 2,
        num_rps = 2,
    ),
    "storage-balance-non-seasonal",
)
dump_sql(
    create_storage_balance_problem(;
        inflows_profile = Dict(("seasonal_storage", 2030, 1) => [1.0, 5.5, 10.0, 2.5]),
        num_timesteps = 2,
        num_rps = 2,
    ),
    "storage-balance-accumulated",
)
dump_sql(
    create_storage_balance_problem(;
        inflows_profile = Dict(("seasonal_storage", 2030, 1) => [1.0, 5.5, 10.0]),
        num_timesteps = 1,
        num_rps = 2,
    ),
    "storage-balance-seasonal-single-scenario",
)
dump_sql(
    create_storage_balance_problem(;
        inflows_profile = Dict(
            ("seasonal_storage", 2030, 1) => [1.0, 5.5, 10.0],
            ("seasonal_storage", 2030, 2) => [10.0, 5.5, 1.0],
        ),
        num_timesteps = 1,
        num_rps = 2,
    ),
    "storage-balance-seasonal-two-scenarios",
)

# --- test-constraint-storage-min-max-level.jl (ConsStorageMinMaxLevelSetup) ---
function create_storage_bounds_problem(;
    assets = Tuple[],
    num_timesteps::Int = 2,
    num_rep_periods::Int = 2,
)
    tulipa = TB.TulipaData()
    TB.add_asset!(tulipa, "consumer", :consumer)
    for asset in assets
        TB.add_asset!(
            tulipa,
            asset.name,
            :storage;
            use_inter_period_constraints = asset.use_inter_period_constraints,
            inter_period_storage_level_bounds = get(asset, :bounds, "inter_period_only"),
            initial_units = 2.0,
            initial_storage_units = 3.0,
            initial_storage_level = get(asset, :initial_storage_level, missing),
            capacity = 5.0,
            capacity_storage_energy = 47.0,
            storage_method_energy = get(asset, :storage_method_energy, "none"),
            energy_to_power_ratio = 7.0,
            investable = get(asset, :investable, false),
            vintage_method = "aggregated",
            storage_loss_from_stored_energy = get(asset, :storage_loss, 0.0),
        )
        TB.add_flow!(tulipa, "consumer", asset.name)
        TB.add_flow!(tulipa, asset.name, "consumer")
        TB.attach_profile!(
            tulipa,
            asset.name,
            :inflows,
            2030,
            get(asset, :inflows_profile, [0.1, 0.2, 0.3, 0.4]),
        )
        for (profile_type, key) in
            ((:max_storage_level, :max_profile), (:min_storage_level, :min_profile))
            profile = get(asset, key, nothing)
            if isnothing(profile)
                continue
            end
            if asset.use_inter_period_constraints
                TB.attach_timeframe_profile!(tulipa, asset.name, profile_type, 2030, profile)
            else
                TB.attach_profile!(tulipa, asset.name, profile_type, 2030, profile)
            end
        end
    end
    connection = TB.create_connection(tulipa, TEM.schema)
    layout = TC.ProfilesTableLayout(; year = :milestone_year, cols_to_crossby = [:scenario])
    TC.cluster!(connection, num_timesteps, num_rep_periods; layout)
    partition_rows = [
        (asset.name, Int32(2030), string(get(asset, :timeframe_partition, 1)), "uniform") for
        asset in assets
    ]
    # `_create_table_for_tests` registers a data frame; materialize it as a table.
    df = DataFrame(partition_rows, [:asset, :milestone_year, :partition, :specification])
    DuckDB.register_data_frame(connection, df, "t_partition_rows")
    DuckDB.query(
        connection,
        "CREATE TABLE assets_timeframe_partitions AS FROM t_partition_rows",
    )
    DuckDB.unregister_data_frame(connection, "t_partition_rows")
    return connection
end

dump_sql(
    create_storage_bounds_problem(;
        assets = [
            (;
                name = "fixed",
                use_inter_period_constraints = false,
                max_profile = fill(0.8, 4),
                min_profile = fill(0.2, 4),
            ),
            (;
                name = "optimized",
                use_inter_period_constraints = false,
                storage_method_energy = "optimize_storage_capacity",
                investable = true,
                max_profile = fill(0.7, 4),
                min_profile = fill(0.1, 4),
            ),
            (;
                name = "ratio",
                use_inter_period_constraints = false,
                storage_method_energy = "use_fixed_energy_to_power_ratio",
                investable = true,
                max_profile = fill(0.9, 4),
                min_profile = fill(0.3, 4),
            ),
        ],
    ),
    "storage-min-max-rep-period-bounds",
)
dump_sql(
    create_storage_bounds_problem(;
        assets = [
            (;
                name = "rep_positive",
                use_inter_period_constraints = false,
                min_profile = fill(0.2, 4),
            ),
            (; name = "rep_zero", use_inter_period_constraints = false, min_profile = zeros(4)),
            (name = "rep_missing", use_inter_period_constraints = false),
            (;
                name = "inter_positive",
                use_inter_period_constraints = true,
                bounds = "inter_period_only",
                min_profile = fill(0.2, 4),
            ),
            (;
                name = "inter_zero",
                use_inter_period_constraints = true,
                bounds = "inter_period_only",
                min_profile = zeros(4),
            ),
            (;
                name = "conservative",
                use_inter_period_constraints = true,
                bounds = "inter_and_intra_rep_period",
                min_profile = zeros(4),
            ),
            (; name = "unbounded", use_inter_period_constraints = true, bounds = "none"),
        ],
    ),
    "storage-min-max-bound-modes",
)
dump_sql(
    create_storage_bounds_problem(;
        assets = [
            (;
                name = "simple_fixed",
                use_inter_period_constraints = true,
                bounds = "inter_period_only",
                max_profile = fill(0.8, 4),
                min_profile = fill(0.2, 4),
            ),
            (;
                name = "simple_optimized",
                use_inter_period_constraints = true,
                bounds = "inter_period_only",
                storage_method_energy = "optimize_storage_capacity",
                investable = true,
                max_profile = fill(0.7, 4),
                min_profile = fill(0.1, 4),
            ),
            (;
                name = "simple_ratio",
                use_inter_period_constraints = true,
                bounds = "inter_period_only",
                storage_method_energy = "use_fixed_energy_to_power_ratio",
                investable = true,
                max_profile = fill(0.9, 4),
                min_profile = fill(0.3, 4),
            ),
        ],
    ),
    "storage-min-max-inter-period-only",
)
dump_sql(
    create_storage_bounds_problem(;
        assets = [
            (;
                name = "cyclic",
                use_inter_period_constraints = true,
                bounds = "inter_and_intra_rep_period",
                storage_loss = 0.1,
                max_profile = fill(0.8, 4),
                min_profile = zeros(4),
            ),
            (;
                name = "fixed_initial",
                use_inter_period_constraints = true,
                bounds = "inter_and_intra_rep_period",
                initial_storage_level = 0.25,
                storage_method_energy = "optimize_storage_capacity",
                investable = true,
                storage_loss = 0.1,
                max_profile = fill(0.7, 4),
                min_profile = fill(0.2, 4),
            ),
            (;
                name = "fixed_ratio",
                use_inter_period_constraints = true,
                bounds = "inter_and_intra_rep_period",
                storage_method_energy = "use_fixed_energy_to_power_ratio",
                investable = true,
                storage_loss = 0.1,
                max_profile = fill(0.6, 4),
                min_profile = fill(0.3, 4),
            ),
        ],
    ),
    "storage-min-max-conservative",
)
dump_sql(
    create_storage_bounds_problem(;
        assets = [(;
            name = "block_storage",
            use_inter_period_constraints = true,
            bounds = "inter_and_intra_rep_period",
            timeframe_partition = 2,
            inflows_profile = collect(0.1:0.1:0.8),
            max_profile = [0.9, 0.8, 0.7, 0.6, 0.8, 0.7, 0.6, 0.5],
            min_profile = [0.1, 0.2, 0.3, 0.4, 0.2, 0.3, 0.4, 0.5],
            storage_loss = 0.1,
        ),],
        num_timesteps = 2,
        num_rep_periods = 2,
    ),
    "storage-min-max-multi-period-blocks",
)

# --- test-inflows.jl ---
let tulipa = TB.TulipaData()
    storage_inflows = Dict("storageA" => 2.5, "storageB" => 5.5)
    TB.add_asset!(tulipa, "generator", :producer)
    TB.add_asset!(tulipa, "consumer", :consumer)
    TB.add_flow!(tulipa, "generator", "consumer")
    TB.add_flow!(tulipa, "consumer", "storageB")
    TB.add_flow!(tulipa, "storageB", "consumer")
    for storage_asset in ("storageA", "storageB")
        TB.add_asset!(
            tulipa,
            storage_asset,
            :storage;
            storage_inflows = storage_inflows[storage_asset],
            use_inter_period_constraints = true,
        )
        TB.add_flow!(tulipa, "consumer", storage_asset)
        TB.add_flow!(tulipa, storage_asset, "consumer")
    end
    inflows_profile = [0.5; 0.25; 0.125]
    TB.attach_profile!(tulipa, "storageA", :inflows, 2030, inflows_profile)
    connection = create_connection(tulipa)
    DuckDB.query(
        connection,
        """
        INSERT INTO assets_profiles BY NAME
        SELECT
            'storageB' AS asset,
            * EXCLUDE (asset),
        FROM assets_profiles WHERE asset = 'storageA'
        """,
    )
    TC.dummy_cluster!(connection; layout = TC.ProfilesTableLayout(; year = :milestone_year))
    dump_sql(connection, "inflows-shared-profile")
end
