"""Run one benchmark per fresh process and save chart-ready timings.

Runs are sequential by default. `--parallel N` runs up to N processes at once.
`--gurobi` solves every case with Gurobi barrier (8 threads, no crossover),
saves the solution, and exports the CSV files, timing each stage.
"""
import argparse
import csv
import hashlib
import json
import os
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

STAGES = [
    "runtime_startup", "packages", "warmup", "jit_compilation", "load", "defaults",
    "optional_tables_and_scenarios", "validation", "partitions", "merged_tables",
    "lowest_resolution", "highest_resolution", "variable_indices", "constraint_indices",
    "profiles_and_model_assembly", "audit", "gurobi_environment", "gurobi_load", "solver",
    "solution_retrieval_and_save", "export_solution", "other_process",
]
PARALLEL_THREADS = 8
GUROBI_THREADS = 8
CASES = ["EU-small-30rp", "EU-big-x4", "EU-huge-x8"]
GUROBI_CASES = ["EU-small-15x2rd"]
# Milestone years 2030, 2040 and 2050 with 10/30/100/365 representative days per year.
MULTIYEAR_CASES = ["EU-MY-10rd", "EU-MY-30rd", "EU-MY-100rd", "EU-MY-365rd"]
# Barrier without crossover stops at a convergence tolerance, so objectives agree only approximately.
OBJECTIVE_TOLERANCE = 1e-4


def fingerprint(paths):
    digest = hashlib.sha256()
    for path in sorted(paths):
        if len(paths) > 1:
            digest.update(str(path).encode("utf-8"))
        with path.open("rb") as file:
            for chunk in iter(lambda: file.read(1024 * 1024), b""):
                digest.update(chunk)
    return digest.hexdigest()


def run(command, implementation, case, sample, output, fingerprints, env=None, gurobi=False):
    launch_unix = time.time()
    start = time.perf_counter()
    completed = subprocess.run(command, text=True, capture_output=True, env=env)
    elapsed = time.perf_counter() - start
    stem = f"{implementation}-{case}-{sample}"
    (output / f"{stem}.log").write_text(
        completed.stdout + completed.stderr, encoding="utf-8"
    )
    if completed.returncode:
        raise RuntimeError(f"Benchmark failed ({completed.returncode}): {output / (stem + '.log')}")
    records = []
    for line in completed.stdout.splitlines():
        if line.startswith("{"):
            records.append(json.loads(line))
    if len(records) != 1:
        raise RuntimeError(f"Expected one JSON result from {stem}, got {len(records)}")
    result = records[0]
    if result["repeat"] != 1 or result["duckdb_version"] != "v1.4.4" or result["duckdb_threads"] != 1:
        raise RuntimeError(f"Wrong repeat count, engine release or thread setting: {stem}")
    if implementation == "rust" and result.get("build_threads") != 1:
        raise RuntimeError(f"Wrong or missing Rust worker count: {stem}")
    if implementation == "rust-parallel" and result.get("build_threads") != PARALLEL_THREADS:
        raise RuntimeError(f"Wrong or missing Rust worker count: {stem}")
    stages = {name: 0.0 for name in STAGES}
    stages["runtime_startup"] = result["script_started_unix"] - launch_unix
    package_jit = result.get("using_compile_seconds", 0.0)
    stages["packages"] = result.get("using_seconds", 0.0) - package_jit
    stages["warmup"] = result.get("warmup_seconds", 0.0)
    phases = result["phase_seconds"][0]
    # Julia reports JIT compilation inside each phase as "jit/<phase>"; move it to its own stage.
    jit = {name[4:]: seconds for name, seconds in phases.items() if name.startswith("jit/")}
    stages["jit_compilation"] = sum(jit.values()) + package_jit + result.get("audit_compile_seconds", 0.0)
    stages["load"] = result["load_seconds"][0] - jit.get("load", 0.0)
    for name in STAGES:
        if name in phases:
            stages[name] = phases[name] - jit.get(name, 0.0)
    assembly = [
        "profiles", "model_assembly", "variables", "availability_expressions",
        "constraints", "objective_and_risk", "matrix_finalization",
    ]
    stages["profiles_and_model_assembly"] = sum(
        phases.get(name, 0.0) - jit.get(name, 0.0) for name in assembly)
    stages["audit"] = result.get("audit_seconds", 0.0) - result.get("audit_compile_seconds", 0.0)
    stages["gurobi_load"] = result.get("gurobi_load", {}).get("seconds", 0.0)
    stages["solver"] = result.get("highs_solve", {}).get("seconds", 0.0)
    if gurobi:
        solve = result.get("gurobi_solve")
        if not solve or solve["status"].lower() != "optimal":
            raise RuntimeError(f"Gurobi did not return an optimal solution: {stem}")
        compile_seconds = lambda name: solve.get(f"{name}_compile_seconds", 0.0)
        stages["jit_compilation"] += sum(compile_seconds(name) for name in
                                         ["load", "optimize", "save_solution", "export"])
        if "gurobi_environment" not in phases:
            stages["gurobi_environment"] = solve["environment_seconds"]
        stages["gurobi_load"] = solve["load_seconds"] - compile_seconds("load")
        stages["solver"] = solve["optimize_seconds"] - compile_seconds("optimize")
        stages["solution_retrieval_and_save"] = (
            solve.get("extract_seconds", 0.0) + solve["save_solution_seconds"]
            - compile_seconds("save_solution"))
        stages["export_solution"] = solve["export_seconds"] - compile_seconds("export")
    # JIT compilation outside the named stages would otherwise be counted as "other".
    stages["jit_compilation"] = max(stages["jit_compilation"], result.get("total_compile_seconds", 0.0))
    stages["other_process"] = elapsed - sum(stages.values())
    if min(stages.values()) < 0:
        raise RuntimeError(f"Timing accounting is negative: {stem}: {stages}")
    result.update(implementation=implementation, case=case, sample=sample, mode="cold", wall_seconds=elapsed,
                  stages=stages, fingerprints=fingerprints)
    (output / f"{stem}.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    return result


def write_timings(results, output):
    with (output / "timings-wide.csv").open("w", newline="", encoding="utf-8") as file:
        writer = csv.DictWriter(file, fieldnames=["case", "implementation", "sample", "mode",
                                                  "duckdb_version", *STAGES, "wall_seconds"])
        writer.writeheader()
        for result in results:
            writer.writerow({**{key: result[key] for key in
                                ["case", "implementation", "sample", "mode", "duckdb_version", "wall_seconds"]},
                             **result["stages"]})
    with (output / "timings-long.csv").open("w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["case", "implementation", "sample", "mode", "stage", "seconds"])
        for result in results:
            for stage, seconds in result["stages"].items():
                writer.writerow([result["case"], result["implementation"], result["sample"],
                                 result["mode"], stage, seconds])


def validate_case(results, case, gurobi=False):
    selected = [result for result in results if result["case"] == case]
    counts = {(r["variables"], r["integer_variables"], r["constraints"], r["nonzeros"])
              for r in selected}
    if len(counts) != 1:
        raise RuntimeError(f"Missing or differing model counts for {case}: {counts}")
    variables = selected[0]["variables"]
    constraints = selected[0]["constraints"]
    if (case in ("EU-small-30rp", "EU-small-15x2rd") and variables >= 1_000_000 or
            case == "EU-big-x4" and variables <= 5_000_000 or
            case == "EU-huge-x8" and (variables < 12_000_000 or constraints < 12_000_000)):
        raise RuntimeError(f"Required size threshold not met: {case}")
    if gurobi:
        objectives = [r["gurobi_solve"]["objective"] for r in selected]
        spread = (max(objectives) - min(objectives)) / max(1.0, abs(min(objectives)))
        if spread > OBJECTIVE_TOLERANCE:
            raise RuntimeError(f"Gurobi objectives differ for {case}: {objectives}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rust", required=True, type=Path)
    parser.add_argument("--julia", required=True, type=Path)
    parser.add_argument("--project", required=True, type=Path)
    parser.add_argument("--cases", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--samples", type=int, default=1)
    parser.add_argument("--case", action="append", choices=CASES + GUROBI_CASES + MULTIYEAR_CASES,
                        help="Run only the selected case(s); defaults to small and big, "
                             "or the Gurobi case with --gurobi.")
    parser.add_argument("--gurobi", action="store_true",
                        help="Solve with Gurobi barrier and save/export the solution.")
    parser.add_argument("--gurobi-home", type=Path,
                        help="Gurobi installation for the Rust runs (use the one Gurobi.jl loads).")
    parser.add_argument("--parallel", type=int, default=1,
                        help="Number of benchmark processes to run at the same time.")
    parser.add_argument("--no-gurobi-load", action="store_true",
                        help="Skip the serial Rust Gurobi load-only check (no Gurobi licence needed).")
    args = parser.parse_args()
    if args.samples < 1 or args.parallel < 1:
        parser.error("--samples and --parallel must be positive")
    cases = list(dict.fromkeys(args.case or (GUROBI_CASES if args.gurobi else CASES[:2])))
    args.output.mkdir(parents=True, exist_ok=True)
    root = Path(__file__).resolve().parents[2]
    source_paths = [*root.joinpath("src").rglob("*.rs"),
                    root / "Cargo.toml", root / "Cargo.lock", root / "build.rs",
                    Path(__file__).resolve(), Path(__file__).with_name("julia_benchmark.jl"),
                    Path(__file__).with_name("rust_benchmark.rs")]
    fingerprints = {"source_sha256": fingerprint(source_paths),
                    "executable_sha256": fingerprint([args.rust.resolve()]),
                    "concurrent_processes": args.parallel}
    rust_env = None
    if args.gurobi_home:
        rust_env = {**os.environ, "GUROBI_HOME": str(args.gurobi_home)}
    implementations = ["rust-parallel", "julia"] if args.gurobi else ["rust", "rust-parallel", "julia"]
    jobs = []
    for case in cases:
        for implementation in implementations:
            for sample in range(1, args.samples + 1):
                if implementation == "rust":
                    command = [str(args.rust), str(args.cases / case),
                               "--threads", "1", "--duckdb-threads", "1"]
                    if not args.no_gurobi_load:
                        command.insert(2, "--gurobi-load")
                elif implementation == "rust-parallel":
                    command = [str(args.rust), str(args.cases / case),
                               "--threads", str(PARALLEL_THREADS), "--duckdb-threads", "1"]
                else:
                    command = [str(args.julia), "--startup-file=no", "--threads=1", f"--project={args.project}",
                               str(Path(__file__).with_name("julia_benchmark.jl")),
                               str(args.cases / case)]
                stem = f"{implementation}-{case}-{sample}"
                if args.gurobi:
                    command += ["--solve-gurobi", str(args.output / "solutions" / stem),
                                "--gurobi-threads", str(GUROBI_THREADS),
                                "--gurobi-log", str(args.output / "gurobi-logs" / f"{stem}.log")]
                env = rust_env if implementation.startswith("rust") else None
                jobs.append((command, implementation, case, sample, env))

    def launch(job):
        command, implementation, case, sample, env = job
        print(f"Running {implementation} {case} sample {sample}", flush=True)
        result = run(command, implementation, case, sample, args.output, fingerprints,
                     env=env, gurobi=args.gurobi)
        print(f"Finished {implementation} {case} sample {sample}: "
              f"{result['wall_seconds']:.1f} s", flush=True)
        return result

    # Start the longest runs first so parallel batches finish together.
    order = sorted(range(len(jobs)), key=lambda i: -cases.index(jobs[i][2]))
    with ThreadPoolExecutor(max_workers=args.parallel) as pool:
        finished = dict(zip(order, pool.map(launch, [jobs[i] for i in order])))
    results = [finished[i] for i in range(len(jobs))]
    if fingerprint([args.rust.resolve()]) != fingerprints["executable_sha256"]:
        raise RuntimeError("Rust executable changed during the benchmark; discard this cohort")
    if fingerprint(source_paths) != fingerprints["source_sha256"]:
        print("Warning: source files changed during the benchmark; the executable did not.",
              file=sys.stderr)
    for case in cases:
        validate_case(results, case, gurobi=args.gurobi)
    write_timings(results, args.output)


if __name__ == "__main__":
    main()
