using Pkg
length(ARGS) == 2 || error("usage: pin_duckdb.jl <benchmark environment> <upstream checkout>")
Pkg.activate(ARGS[1])
Pkg.develop(path = ARGS[2])
Pkg.add([
    PackageSpec(name = "DuckDB", version = v"1.4.4"),
    PackageSpec(name = "DuckDB_jll", version = v"1.4.4+0"),
])
Pkg.pin(["DuckDB", "DuckDB_jll"])
Pkg.add(["TulipaIO", "JuMP", "HiGHS", "JSON3"])
include("versions.jl")
