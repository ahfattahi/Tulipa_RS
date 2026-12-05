length(ARGS) == 1 || error("Usage: all-models.jl <upstream test/inputs>")
input_root = only(ARGS)
output_root = joinpath(@__DIR__, "..", "fixtures", "upstream-models")
mkpath(output_root)
for fixture in sort(readdir(input_root))
    input = joinpath(input_root, fixture)
    isdir(input) || continue
    empty!(ARGS)
    append!(ARGS, [input, joinpath(output_root, fixture * ".tsv"), "--no-solve", "--infer-schema"])
    println("REFERENCE ", fixture)
    include("tiny-model.jl")
end
