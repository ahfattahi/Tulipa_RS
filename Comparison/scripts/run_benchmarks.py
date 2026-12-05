"""Run one benchmark per fresh process, sequentially, and save chart-ready timings."""
import argparse
import csv
import hashlib
import json
import subprocess
import time
from pathlib import Path

STAGES = [
    "runtime_startup", "packages", "warmup", "jit_compilation", "load", "defaults",
    "optional_tables_and_scenarios", "validation", "partitions", "merged_tables",
    "lowest_resolution", "highest_resolution", "variable_indices", "constraint_indices",
    "profiles_and_model_assembly", "audit", "gurobi_load", "solver", "other_process",
]
PARALLEL_THREADS = 8
CASES = ["EU-small-30rp", "EU-big-x4", "EU-huge-x8"]


def fingerprint(paths):
    digest = hashlib.sha256()
    for path in sorted(paths):
        if len(paths) > 1:
            digest.update(str(path).encode("utf-8"))
        with path.open("rb") as file:
            for chunk in iter(lambda: file.read(1024 * 1024), b""):
                digest.update(chunk)
    return digest.hexdigest()


def run(command, implementation, case, sample, output, fingerprints):
    launch_unix = time.time()
    start = time.perf_counter()
    completed = subprocess.run(command, text=True, capture_output=True)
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


def validate_case(results, case):
    selected = [result for result in results if result["case"] == case]
    counts = {(r["variables"], r["integer_variables"], r["constraints"], r["nonzeros"])
              for r in selected}
    if len(counts) != 1:
        raise RuntimeError(f"Missing or differing model counts for {case}: {counts}")
    variables = selected[0]["variables"]
    constraints = selected[0]["constraints"]
    if (case == "EU-small-30rp" and variables >= 1_000_000 or
            case == "EU-big-x4" and variables <= 5_000_000 or
            case == "EU-huge-x8" and (variables < 12_000_000 or constraints < 12_000_000)):
        raise RuntimeError(f"Required size threshold not met: {case}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rust", required=True, type=Path)
    parser.add_argument("--julia", required=True, type=Path)
    parser.add_argument("--project", required=True, type=Path)
    parser.add_argument("--cases", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--samples", type=int, default=1)
    parser.add_argument("--case", action="append", choices=CASES,
                        help="Run only the selected case(s); defaults to small and big.")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    cases = list(dict.fromkeys(args.case or CASES[:2]))
    args.output.mkdir(parents=True, exist_ok=True)
    root = Path(__file__).resolve().parents[2]
    source_paths = [*root.joinpath("src").rglob("*.rs"),
                    root / "Cargo.toml", root / "Cargo.lock", root / "build.rs",
                    Path(__file__).resolve(), Path(__file__).with_name("julia_benchmark.jl"),
                    Path(__file__).with_name("rust_benchmark.rs")]
    fingerprints = {"source_sha256": fingerprint(source_paths),
                    "executable_sha256": fingerprint([args.rust.resolve()])}
    results = []
    for case in cases:
        for implementation in ["rust", "rust-parallel", "julia"]:
            for sample in range(1, args.samples + 1):
                if implementation == "rust":
                    command = [str(args.rust), str(args.cases / case), "--gurobi-load",
                               "--threads", "1", "--duckdb-threads", "1"]
                elif implementation == "rust-parallel":
                    command = [str(args.rust), str(args.cases / case),
                               "--threads", str(PARALLEL_THREADS), "--duckdb-threads", "1"]
                else:
                    command = [str(args.julia), "--startup-file=no", "--threads=1", f"--project={args.project}",
                               str(Path(__file__).with_name("julia_benchmark.jl")),
                               str(args.cases / case)]
                print(f"Running {implementation} {case} sample {sample}", flush=True)
                results.append(run(command, implementation, case, sample, args.output, fingerprints))
    if (fingerprint(source_paths) != fingerprints["source_sha256"] or
            fingerprint([args.rust.resolve()]) != fingerprints["executable_sha256"]):
        raise RuntimeError("Source or Rust executable changed during the benchmark; discard this cohort")
    for case in cases:
        validate_case(results, case)
    write_timings(results, args.output)


if __name__ == "__main__":
    main()
