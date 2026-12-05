using TulipaEnergyModel, TulipaIO, DuckDB, Test

length(ARGS) == 1 || error("Usage: defaults.jl <Tiny fixture directory>")
connection = DuckDB.DB()
TulipaIO.read_csv_folder(
    connection,
    ARGS[1];
    schemas = TulipaEnergyModel.schema_per_table_name,
)
DuckDB.query(
    connection,
    """
    ALTER TABLE asset DROP COLUMN capacity;
    ALTER TABLE asset ADD COLUMN capacity DOUBLE;
    UPDATE asset SET capacity = CASE WHEN length(asset) > 4 THEN 5 ELSE NULL END;
    ALTER TABLE asset DROP COLUMN inter_period_storage_level_bounds;
    ALTER TABLE asset ADD COLUMN extra VARCHAR;
    UPDATE asset SET extra = 'kept';
    """,
)
TulipaEnergyModel.populate_with_defaults!(connection)
row = only(DuckDB.query(
    connection,
    """
    SELECT count(*) FILTER (WHERE capacity = 0) AS zeros,
           count(*) FILTER (WHERE capacity = 5) AS fives,
           count(*) FILTER (WHERE inter_period_storage_level_bounds = 'inter_period_only') AS bounds,
           count(*) FILTER (WHERE extra = 'kept') AS extras
    FROM asset
    """,
))
@test (row.zeros, row.fives, row.bounds, row.extras) == (4, 2, 6, 6)
@test only(DuckDB.query(connection, "SELECT discount_year FROM model_parameters")).discount_year ==
      only(DuckDB.query(connection, "SELECT MIN(milestone_year) AS year FROM rep_periods_data")).year
println("Tiny defaults: zeros=$(row.zeros), fives=$(row.fives), bounds=$(row.bounds), extras=$(row.extras)")
