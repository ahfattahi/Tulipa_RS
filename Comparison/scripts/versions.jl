using DuckDB, Pkg
connection = DuckDB.DBInterface.connect(DuckDB.DB)
println("ENGINE=", only(only(DuckDB.DBInterface.execute(connection, "SELECT version()"))))
Pkg.status(["DuckDB", "DuckDB_jll"]; mode = Pkg.PKGMODE_MANIFEST)
