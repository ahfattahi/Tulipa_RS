"""Generate evidence-linked TNO charts and compile the Rust/Julia presentation."""
import csv
import json
import math
import shutil
import statistics
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "Comparison" / "results"
DECK = ROOT / "TNO-Slide-Template"
OUTPUT = DECK / "generated"
COUNT_KEYS = ("variables", "integer_variables", "constraints", "nonzeros")
COLORS = {
    "Load": "TNOorange",
    "Build": "TNOblue",
    "Preparation": "TNOlightBlue!60",
    "Validation": "TNOorange!65",
    "Assembly": "TNOdarkBlue",
    "Launch / packages": "TNOink!45",
    "Audit": "TNOlightBlue",
    "Gurobi handoff": "TNOorange!40",
    "Other": "TNOink!20",
    "Rust": "TNOblue",
    "Julia": "TNOorange",
    "Constraints": "TNOdarkBlue",
    "Variables": "TNOlightBlue",
    "Expressions / objective": "TNOorange",
    "Matrix finalization": "TNOink!40",
    "Time removed": "TNOblue",
    "Time remaining": "TNOink!20",
}
DISPLAY_NAMES = {"rust": r"\TulipaRS", "julia": r"\TulipModel"}


def read_record(path):
    raw = path.read_bytes()
    encoding = "utf-16" if raw.startswith((b"\xff\xfe", b"\xfe\xff")) else "utf-8-sig"
    text = raw.decode(encoding)
    if path.suffix == ".json":
        return json.loads(text)
    records = [
        json.loads(line) for line in text.splitlines()
        if line.lstrip().startswith("{")
    ]
    if len(records) != 1:
        raise ValueError(f"Expected exactly one JSON record in {path}")
    return records[0]


def samples(records):
    values = []
    for record in records:
        loads, builds = record["load_seconds"], record["build_seconds"]
        if len(loads) != record["repeat"] or len(builds) != record["repeat"]:
            raise ValueError("Timing samples do not match repeat count")
        for load, build in zip(loads, builds):
            if not all(math.isfinite(x) and x >= 0 for x in (load, build)):
                raise ValueError("Invalid timing")
            values.append((load + build, load, build))
    return sorted(values)


def summary(records):
    values = samples(records)
    # All retained groups have an odd sample count: use the actual median run
    # so the stacked segments add exactly to the headline median.
    if len(values) % 2 != 1:
        raise ValueError("Expected an odd number of samples")
    total, load, build = values[len(values) // 2]
    return dict(
        total=total, load=load, build=build, n=len(values),
        minimum=values[0][0], maximum=values[-1][0],
        after_build_gb=statistics.median(
            r["peak_memory_bytes_after_build"] for r in records
        ) / 1e9,
        process_peak_gb=statistics.median(r["peak_memory_bytes"] for r in records) / 1e9,
    )


def check_counts(records):
    counts = {tuple(r[key] for key in COUNT_KEYS) for r in records}
    if len(counts) != 1:
        raise ValueError(f"Model counts differ: {counts}")


def chart(name, rows, maximum, ticks, unit="seconds", legends=None):
    """Write vector stacked bars on a common linear axis, without hidden breaks."""
    if any(sum(parts.values()) > maximum for _, parts in rows):
        raise ValueError(f"Chart axis too short: {name}")
    width, spacing, height = 10.0, 0.65, 0.40
    top = (len(rows) - 1) * spacing
    lines = [r"\begin{tikzpicture}[x=1cm,y=1cm]"]
    for tick in ticks:
        x = tick / maximum * width
        lines += [
            rf"\draw[TNOink!10] ({x:.5f},-0.30) -- ({x:.5f},{top + .3:.5f});",
            rf"\node[font=\scriptsize,text=TNOmuted,anchor=north,inner sep=0] at ({x:.5f},-0.34) {{{tick:g}}};",
        ]
    lines.append(
        rf"\node[font=\scriptsize,text=TNOmuted,anchor=north east,inner sep=0] at ({width:.5f},-0.72) {{{unit}}};"
    )
    for index, (label, parts) in enumerate(rows):
        y = top - index * spacing
        lines.append(
            rf"\node[font=\small\bfseries,anchor=east] at (-0.15,{y:.5f}) {{{label}}};"
        )
        offset = 0.0
        for stage, value in parts.items():
            if not math.isfinite(value) or value < 0:
                raise ValueError(f"Invalid chart segment: {name}/{stage}")
            segment = value / maximum * width
            lines.append(
                rf"\fill[{COLORS[stage]}] ({offset:.5f},{y-height/2:.5f}) "
                rf"rectangle ({offset+segment:.5f},{y+height/2:.5f});"
            )
            if segment >= 0.85:
                dark = stage in ("Build", "Assembly", "Rust", "Constraints", "Audit", "Time removed")
                text = "white" if dark else "TNOink"
                lines.append(
                    rf"\node[font=\scriptsize\bfseries,text={text}] at "
                    rf"({offset+segment/2:.5f},{y:.5f}) {{{value:.1f}}};"
                )
            offset += segment
        total = sum(parts.values())
        lines.append(
            rf"\node[font=\small\bfseries,text=TNOblue,anchor=west] at "
            rf"({offset+.12:.5f},{y:.5f}) {{{total:.2f}}};"
        )
    lines.append(r"\end{tikzpicture}")
    if legends is None:
        legends = list(dict.fromkeys(stage for _, parts in rows for stage in parts))
    lines += [r"\par\vspace{1mm}{\scriptsize"]
    for index, stage in enumerate(legends):
        if index and index % 4 == 0:
            lines.append(r"\par\vspace{1mm}")
        lines.append(
            rf"\textcolor{{{COLORS[stage]}}}{{\rule{{2.4mm}}{{2.4mm}}}}"
            rf"\, {stage}\hspace{{3mm}}"
        )
    lines.append("}")
    (OUTPUT / f"{name}.tex").write_text("\n".join(lines) + "\n", encoding="ascii")


def cold_parts(record, include_process):
    stages = record["stages"]
    preparation = sum(stages[key] for key in (
        "defaults", "optional_tables_and_scenarios", "partitions", "merged_tables",
        "lowest_resolution", "highest_resolution", "variable_indices", "constraint_indices",
    ))
    parts = {
        "Load": stages["load"], "Preparation": preparation,
        "Validation": stages["validation"],
        "Assembly": stages["profiles_and_model_assembly"],
    }
    pipeline = record["load_seconds"][0] + record["build_seconds"][0]
    residual = pipeline - sum(parts.values())
    if residual < -1e-6:
        raise ValueError("Phases exceed pipeline time")
    parts["Other"] = max(0, residual)
    if include_process:
        parts = {
            "Launch / packages": stages["runtime_startup"] + stages["packages"],
            **parts, "Audit": stages["audit"], "Gurobi handoff": stages["gurobi_load"],
        }
        residual = record["wall_seconds"] - sum(parts.values())
        if residual < -1e-6:
            raise ValueError("Stages exceed wall time")
        parts["Other"] += max(0, residual)
        if not math.isclose(sum(parts.values()), record["wall_seconds"], abs_tol=1e-6):
            raise ValueError("Cold process timing accounting failed")
    return parts


def three_case_chart(name, cases, memory=False):
    """Use labelled per-case axes so all three scales remain readable."""
    lines = [r"\begin{tikzpicture}[x=1cm,y=1cm]"]
    for index, (label, case, pair) in enumerate(cases):
        y = (2 - index) * 1.50 + 0.60
        if memory:
            maximum, ticks = {
                "Small": (1.2, [0, .4, .8, 1.2]),
                "Medium": (4, [0, 1, 2, 3, 4]),
                "Large": (23, [0, 5, 10, 15, 20]),
            }[label]
        else:
            maximum, ticks = {
                "Small": (3, [0, 1, 2, 3]),
                "Medium": (22, [0, 5, 10, 15, 20]),
                "Large": (800, [0, 200, 400, 600, 800]),
            }[label]
        for tick in ticks:
            x = tick / maximum * 10
            lines.append(rf"\draw[TNOink!10] ({x:.5f},{y-.25:.5f}) -- ({x:.5f},{y+.55:.5f});")
            lines.append(
                rf"\node[font=\scriptsize,text=TNOmuted,anchor=north,inner sep=0] "
                rf"at ({x:.5f},{y-.33:.5f}) {{{tick:g}}};"
            )
        for impl, offset_y in (("rust", .35), ("julia", -.05)):
            row_y = y + offset_y
            lines.append(
                rf"\node[font=\scriptsize\bfseries,anchor=east,inner sep=0] at "
                rf"(-.15,{row_y:.5f}) {{{label} {DISPLAY_NAMES[impl]}}};"
            )
            parts = {impl.title(): pair[impl]["after_build_gb"]} if memory else {
                "Load": pair[impl]["load"], "Build": pair[impl]["build"],
            }
            offset = 0
            for stage, value in parts.items():
                segment = value / maximum * 10
                lines.append(
                    rf"\fill[{COLORS[stage]}] ({offset:.5f},{row_y-.14:.5f}) "
                    rf"rectangle ({offset+segment:.5f},{row_y+.14:.5f});"
                )
                offset += segment
            total = sum(parts.values())
            if total > maximum:
                raise ValueError(f"Chart axis too short: {name}/{case}")
            lines.append(
                rf"\node[font=\small\bfseries,text=TNOblue,anchor=west,inner sep=0] "
                rf"at ({offset+.12:.5f},{row_y:.5f}) {{{total:.2f}}};"
            )
    lines.append(r"\end{tikzpicture}")
    legends = ["Rust", "Julia"] if memory else ["Load", "Build"]
    lines.append(r"\par\vspace{1mm}{\scriptsize")
    for stage in legends:
        display = DISPLAY_NAMES[stage.lower()] if memory else stage
        lines.append(
            rf"\textcolor{{{COLORS[stage]}}}{{\rule{{2.4mm}}{{2.4mm}}}}"
            rf"\, {display}\hspace{{3mm}}"
        )
    lines.append("}")
    (OUTPUT / f"{name}.tex").write_text("\n".join(lines) + "\n", encoding="ascii")


def main():
    if not (DECK / "beamerthemeTNO.sty").exists():
        raise FileNotFoundError("Clone TNO-Slide-Template into the workspace first")
    OUTPUT.mkdir(exist_ok=True)
    groups = {}
    for case in ("EU-small-30rp", "EU-big-x4"):
        rust = [read_record(p) for p in sorted(RESULTS.glob(f"rust-{case}-isolated-*.log"))]
        julia = [read_record(p) for p in sorted(RESULTS.glob(f"julia-{case}-isolated*.log"))]
        if not rust or not julia:
            raise ValueError(f"Missing isolated evidence: {case}")
        check_counts(rust + julia)
        groups[case] = {"rust": summary(rust), "julia": summary(julia)}
    norse_records = {impl: read_record(RESULTS / f"{impl}-Norse.log") for impl in ("rust", "julia")}
    check_counts(list(norse_records.values()))
    groups["Norse"] = {impl: summary([record]) for impl, record in norse_records.items()}
    cold = {
        impl: read_record(RESULTS / "matched-cold" / f"{impl}-EU-small-30rp-1.json")
        for impl in ("rust", "julia")
    }
    check_counts(list(cold.values()))
    cold_big = read_record(RESULTS / "matched-cold" / "rust-EU-big-x4-1.json")
    for record in [*cold.values(), cold_big]:
        if record["duckdb_version"] != "v1.4.4" or record["repeat"] != 1:
            raise ValueError("Cold evidence must use the matched engine, one sample")
        if not math.isclose(sum(record["stages"].values()), record["wall_seconds"], abs_tol=1e-6):
            raise ValueError("Raw stage accounting does not match wall time")

    macros, metrics = [], {}

    def metric(name, value, digits=1):
        metrics[name] = value
        macros.append(rf"\newcommand\{name}{{{value:.{digits}f}}}")

    for label, case, maximum, ticks in (
        ("Small", "EU-small-30rp", 22, [0, 5, 10, 15, 20]),
        ("Big", "EU-big-x4", 800, [0, 200, 400, 600, 800]),
    ):
        pair = groups[case]
        chart(label.lower() + "-warm", [
            (impl.title(), {"Load": pair[impl]["load"], "Build": pair[impl]["build"]})
            for impl in ("rust", "julia")
        ], maximum, ticks)
        r, j = pair["rust"], pair["julia"]
        for suffix, value in (
            ("Rust", r["total"]), ("Julia", j["total"]),
            ("Speedup", j["total"] / r["total"]),
            ("Saved", j["total"] - r["total"]),
            ("Reduction", (1 - r["total"] / j["total"]) * 100),
            ("RustMin", r["minimum"]), ("RustMax", r["maximum"]),
            ("JuliaMin", j["minimum"]), ("JuliaMax", j["maximum"]),
            ("MemoryReduction", (1 - r["after_build_gb"] / j["after_build_gb"]) * 100),
        ):
            metric(label + suffix, value)
        metric(label + "RustMemory", r["after_build_gb"], 2)
        metric(label + "JuliaMemory", j["after_build_gb"], 2)

    chart("memory", [
        (f"{label} {impl.title()}", {impl.title(): groups[case][impl]["after_build_gb"]})
        for label, case in (("Small", "EU-small-30rp"), ("Big", "EU-big-x4"), ("Norse", "Norse"))
        for impl in ("rust", "julia")
    ], 23, [0, 5, 10, 15, 20], "GB (decimal), peak through build")
    chart("saved", [
        ("Small", {
            "Load": groups["EU-small-30rp"]["julia"]["load"] - groups["EU-small-30rp"]["rust"]["load"],
            "Build": groups["EU-small-30rp"]["julia"]["build"] - groups["EU-small-30rp"]["rust"]["build"],
        }),
        ("Big", {
            "Load": groups["EU-big-x4"]["julia"]["load"] - groups["EU-big-x4"]["rust"]["load"],
            "Build": groups["EU-big-x4"]["julia"]["build"] - groups["EU-big-x4"]["rust"]["build"],
        }),
    ], 700, [0, 100, 200, 300, 400, 500, 600, 700], "seconds saved: Julia minus Rust")
    rust_scale = groups["EU-big-x4"]["rust"]["total"] / groups["EU-small-30rp"]["rust"]["total"]
    julia_scale = groups["EU-big-x4"]["julia"]["total"] / groups["EU-small-30rp"]["julia"]["total"]
    metric("RustScale", rust_scale)
    metric("JuliaScale", julia_scale)
    metric("VariableScale", cold_big["variables"] / cold["rust"]["variables"])
    chart("scaling", [
        ("Small Rust", {"Rust": 1}), ("Big Rust", {"Rust": rust_scale}),
        ("Small Julia", {"Julia": 1}), ("Big Julia", {"Julia": julia_scale}),
    ], 42, [0, 10, 20, 30, 40], "load + build time / own small-case time")
    process_parts = {impl: cold_parts(record, True) for impl, record in cold.items()}
    pipeline_parts = {impl: cold_parts(record, False) for impl, record in cold.items()}
    chart("cold-process", [(impl.title(), process_parts[impl]) for impl in ("rust", "julia")],
          50, [0, 10, 20, 30, 40, 50])
    chart("cold-pipeline", [(impl.title(), pipeline_parts[impl]) for impl in ("rust", "julia")],
          36, [0, 5, 10, 15, 20, 25, 30, 35])
    for label, impl in (("Rust", "rust"), ("Julia", "julia")):
        metric("Cold" + label, cold[impl]["wall_seconds"], 2)
        metric("Pipeline" + label, sum(pipeline_parts[impl].values()), 2)
    metric("ColdSpeedup", cold["julia"]["wall_seconds"] / cold["rust"]["wall_seconds"])
    metric("PipelineSpeedup", sum(pipeline_parts["julia"].values()) / sum(pipeline_parts["rust"].values()))
    assembly_saved = pipeline_parts["julia"]["Assembly"] - pipeline_parts["rust"]["Assembly"]
    pipeline_saved = sum(pipeline_parts["julia"].values()) - sum(pipeline_parts["rust"].values())
    metric("AssemblySaved", assembly_saved, 2)
    metric("AssemblyShare", 100 * assembly_saved / pipeline_saved)
    metric("ValidationRust", pipeline_parts["rust"]["Validation"], 2)
    metric("ValidationJulia", pipeline_parts["julia"]["Validation"], 2)
    metric("BigColdPipeline", cold_big["load_seconds"][0] + cold_big["build_seconds"][0], 2)
    metric("BigColdWall", cold_big["wall_seconds"], 2)
    phases = cold_big["phase_seconds"][0]
    detail = {
        "Preparation": sum(phases[key] for key in (
            "defaults", "optional_tables_and_scenarios", "partitions", "merged_tables",
            "lowest_resolution", "highest_resolution", "variable_indices", "constraint_indices",
        )),
        "Validation": phases["validation"],
        "Variables": phases["variables"],
        "Constraints": phases["constraints"],
        "Expressions / objective": phases["availability_expressions"] + phases["objective_and_risk"],
        "Matrix finalization": phases["matrix_finalization"],
    }
    detail["Other"] = cold_big["build_seconds"][0] - sum(detail.values())
    chart("big-build-share", [("Rust build", {k: 100 * v / cold_big["build_seconds"][0] for k, v in detail.items()})],
          100, [0, 20, 40, 60, 80, 100], "percent of 75.08-second build")
    metric("BigPreparation", detail["Preparation"], 2)
    metric("BigConstraints", detail["Constraints"], 2)
    metric("BigConstraintShare", 100 * detail["Constraints"] / cold_big["build_seconds"][0])
    metric("BigPreparationShare", 100 * detail["Preparation"] / cold_big["build_seconds"][0])
    cases = [
        ("Small", "Norse", groups["Norse"]),
        ("Medium", "EU-small-30rp", groups["EU-small-30rp"]),
        ("Large", "EU-big-x4", groups["EU-big-x4"]),
    ]
    savings_rows = []
    for label, case, pair in cases:
        r, j = pair["rust"], pair["julia"]
        reduction = 100 * (1 - r["total"] / j["total"])
        metric("Case" + label + "Speedup", j["total"] / r["total"])
        metric("Case" + label + "Saved", j["total"] - r["total"], 2)
        metric("Case" + label + "MemoryReduction",
               100 * (1 - r["after_build_gb"] / j["after_build_gb"]))
        savings_rows.append((label, {"Time removed": reduction, "Time remaining": 100 - reduction}))
    three_case_chart("three-case-times", cases)
    three_case_chart("three-case-memory", cases, memory=True)
    chart("three-case-savings", savings_rows, 100, [0, 20, 40, 60, 80, 100],
          "percent of reference load + build time")

    (OUTPUT / "metrics.tex").write_text("\n".join(macros) + "\n", encoding="ascii")
    (OUTPUT / "analysis.json").write_text(json.dumps({
        "isolated": groups, "metrics": metrics,
        "presentation_cases": {label: case for label, case, _ in cases},
        "matched_cold_small": {
            impl: {"pipeline": pipeline_parts[impl], "process": process_parts[impl]}
            for impl in ("rust", "julia")
        },
        "missing_evidence": ["matched-cold/julia-EU-big-x4-1.json"],
        "memory_definition": "peak_memory_bytes_after_build / 1e9; not final process peak",
        "timing_definition": "median of paired per-run load + build; actual median-run segments",
    }, indent=2) + "\n", encoding="ascii")
    with (OUTPUT / "chart-data.csv").open("w", newline="", encoding="ascii") as file:
        writer = csv.writer(file)
        writer.writerow(["cohort", "case", "implementation", "stage", "seconds"])
        for case, pair in groups.items():
            for impl, data in pair.items():
                for stage in ("load", "build"):
                    writer.writerow(["isolated_median_run", case, impl, stage, data[stage]])
        for impl, parts in process_parts.items():
            for stage, value in parts.items():
                writer.writerow(["matched_cold_one_run", "EU-small-30rp", impl, stage, value])
    engine = shutil.which("lualatex")
    if engine is None:
        raise FileNotFoundError("LuaLaTeX is required to compile the supplied TNO fonts")
    for _ in range(2):
        subprocess.run(
            [engine, "-interaction=nonstopmode", "-halt-on-error", "rust-vs-julia.tex"],
            cwd=DECK, check=True,
        )
    log = (DECK / "rust-vs-julia.log").read_text(encoding="utf-8", errors="replace")
    if "Overfull " in log or "Missing character:" in log:
        raise RuntimeError("Presentation has overflow or missing glyphs; inspect rust-vs-julia.log")
    print(json.dumps(metrics, indent=2))
    print(f"Presentation: {DECK / 'rust-vs-julia.pdf'}")


if __name__ == "__main__":
    main()
