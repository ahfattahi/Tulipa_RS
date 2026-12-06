"""Build the TNO comparison deck from verified cold-process benchmark results."""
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
SOURCES = ROOT / "Comparison" / "slides"
CASES = [
    ("Small", "EU-small-30rp", "final-cold", 50, [0, 10, 20, 30, 40, 50]),
    ("Big", "EU-big-x4", "final-cold", 900, [0, 300, 600, 900]),
    ("Huge", "EU-huge-x8", "final-huge-cold", 3000, [0, 1000, 2000, 3000]),
]
CASE_DESCRIPTIONS = {
    "Small": "EU, 30 representative periods",
    "Big": "4 independent EU copies",
    "Huge": "8 independent EU copies",
}
# Benchmark-harness checks that are not part of a Tulipa run; excluded from comparison bars.
DIAGNOSTICS = ("Audit", "Gurobi load")
LEGEND_NOTES = [
    ("Startup / imports", "start the executable; Julia also loads its packages (TulipaEnergyModel, JuMP, DuckDB)."),
    ("JIT", "Julia just-in-time compilation of code on first use in a fresh process; Rust is compiled ahead of time, so 0."),
    ("CSV", "read the input CSV files into DuckDB tables."),
    ("Validation", "Tulipa input-data checks (schema, types, value and consistency rules) before building."),
    ("Preparation", "DuckDB SQL that derives model indices: default values, scenarios, time-block partitions, "
                    "merged/lowest/highest-resolution tables, and the variable and constraint index tables."),
    ("Assembly", "create the variables, constraint rows and objective from those tables and the profiles, "
                 "i.e. the solver-ready model (JuMP model in Julia; sparse matrix in Rust)."),
    ("Other", "remaining process time outside the named stages, mainly releasing memory and process exit."),
]
IMPLEMENTATIONS = ["rust", "rust-parallel", "julia"]
DISPLAY_NAMES = {"rust": "Rust 1 worker", "rust-parallel": "Rust 8 workers", "julia": "Julia"}
MAIN_NAMES = {"rust-parallel": r"Tulipa\_RS", "julia": "Tulipa.jl"}
STAGE_GROUPS = {
    "Startup / imports": ["runtime_startup", "packages", "warmup"],
    "JIT": ["jit_compilation"],
    "CSV": ["load"],
    "Preparation": [
        "defaults", "optional_tables_and_scenarios", "partitions", "merged_tables",
        "lowest_resolution", "highest_resolution", "variable_indices", "constraint_indices",
    ],
    "Validation": ["validation"],
    "Assembly": ["profiles_and_model_assembly"],
    "Audit": ["audit"],
    "Gurobi load": ["gurobi_load"],
    "Other": ["solver", "other_process"],
}
GUROBI_COHORT = "gurobi-cold"
GUROBI_CASES = [("Small", "EU-small-15x2rd", "gurobi-small-15x2"), ("Big", "EU-400rd", GUROBI_COHORT),
                ("Huge", "EU-800rd", GUROBI_COHORT)]
GUROBI_CASE_DESCRIPTIONS = {
    "Small": "30",  # 15 k-medoid days x 2
    "Big": "400",
    "Huge": "800",
}
GUROBI_STAGE_GROUPS = {
    "Startup / imports": ["runtime_startup", "packages", "warmup"],
    "JIT": ["jit_compilation"],
    "CSV": ["load"],
    "Preparation": STAGE_GROUPS["Preparation"],
    "Validation": ["validation"],
    "Assembly": ["profiles_and_model_assembly"],
    "Audit": ["audit"],
    "To Gurobi": ["gurobi_environment", "gurobi_load"],
    "Gurobi solve": ["solver"],
    "Save solution": ["solution_retrieval_and_save"],
    "CSV export": ["export_solution"],
    "Other": ["other_process"],
}
GUROBI_DIAGNOSTICS = ("Audit",)
GUROBI_LEGEND_NOTES = [
    ("Startup / imports", "start the executable; Julia also loads its packages (TulipaEnergyModel, JuMP, DuckDB, Gurobi)."),
    ("JIT", "Julia just-in-time compilation in the fresh process, including solve and save code; Rust: 0."),
    ("CSV", "read the input CSV files into DuckDB tables."),
    ("Validation", "Tulipa input-data checks before building."),
    ("Preparation", "DuckDB SQL that derives defaults, partitions, resolutions and the variable/constraint index tables."),
    ("Assembly", "create variables, constraints and objective (JuMP model in Julia; sparse matrix in Rust)."),
    ("To Gurobi", "start the Gurobi environment (license check) and copy the model into Gurobi."),
    ("Gurobi solve", "Gurobi optimization: barrier, 8 threads, no crossover (identical settings)."),
    ("Save solution", "read primal values and duals back from Gurobi; write them and the objective breakdown into DuckDB."),
    ("CSV export", "write the result tables (variables, duals, objective breakdown) to CSV files."),
    ("Other", "remaining process time, mainly releasing memory and process exit."),
]
COLORS = {
    "Startup / imports": "TNOink!45", "JIT": "StagePurple",
    "CSV": "StageGreen", "Preparation": "TNOlightBlue!65",
    "Validation": "StageGold", "Assembly": "TNOdarkBlue",
    "Audit": "StageTeal", "Gurobi load": "TNOorange", "Other": "TNOink!20",
    "rust": "TNOblue", "rust-parallel": "StageTeal", "julia": "TNOorange",
    "To Gurobi": "StageRed!45", "Gurobi solve": "StageRed", "Save solution": "StageTeal",
    "CSV export": "TNOink!60",
}


def read_groups():
    groups = {}
    for label, case, cohort, _, _ in CASES:
        pair = {}
        counts = set()
        for implementation in IMPLEMENTATIONS:
            paths = sorted((RESULTS / cohort).glob(f"{implementation}-{case}-*.json"))
            records = [json.loads(path.read_text(encoding="utf-8")) for path in paths]
            if not records:
                raise ValueError(f"Missing evidence: {case}/{implementation}")
            for record in records:
                if (record["implementation"] != implementation or record["repeat"] != 1
                        or record["duckdb_version"] != "v1.4.4" or record["duckdb_threads"] != 1):
                    raise ValueError(f"Unexpected benchmark configuration: {case}/{implementation}")
                if implementation != "julia":
                    expected = 8 if implementation == "rust-parallel" else 1
                    if record["build_threads"] != expected:
                        raise ValueError("Unexpected Rust worker count")
                stages = record["stages"]
                mapped = [stage for values in STAGE_GROUPS.values() for stage in values]
                if set(stages) != set(mapped) or len(mapped) != len(set(mapped)):
                    raise ValueError("Chart grouping must cover every measured stage exactly once")
                if any(not math.isfinite(value) or value < 0 for value in stages.values()):
                    raise ValueError("Invalid stage time")
                if not math.isclose(sum(stages.values()), record["wall_seconds"], abs_tol=1e-9):
                    raise ValueError("Stage times do not sum to measured wall time")
                counts.add(tuple(record[key] for key in (
                    "variables", "integer_variables", "constraints", "nonzeros")))
            grouped = {
                name: statistics.median(sum(r["stages"][stage] for stage in stages) for r in records)
                for name, stages in STAGE_GROUPS.items()
            }
            wall = statistics.median(r["wall_seconds"] for r in records)
            if not math.isclose(sum(grouped.values()), wall, abs_tol=1e-9):
                raise ValueError("Stacked medians do not sum to median wall time")
            pair[implementation] = {
                "stages": grouped, "wall": wall, "samples": len(records),
                "run": wall - sum(grouped[name] for name in DIAGNOSTICS),
                "startup_pipeline": statistics.median(
                    r["stages"]["runtime_startup"] + r.get("using_seconds", 0)
                    + r.get("warmup_seconds", 0) + r["load_seconds"][0] + r["build_seconds"][0]
                    for r in records),
                "build_gb": statistics.median(r["peak_memory_bytes_after_build"] for r in records) / 1e9,
                "final_gb": statistics.median(r["peak_memory_bytes"] for r in records) / 1e9,
                "source_files": [str(path.relative_to(ROOT)) for path in paths],
                "records": records,
            }
        if len(counts) != 1:
            raise ValueError(f"Model counts differ for {case}")
        groups[label] = {"case": case, "counts": list(counts.pop()), "implementations": pair}
    return groups


def read_gurobi_groups():
    groups = {}
    mapped = [stage for values in GUROBI_STAGE_GROUPS.values() for stage in values]
    if len(mapped) != len(set(mapped)):
        raise ValueError("Gurobi chart grouping must use every stage exactly once")
    for label, case, cohort in GUROBI_CASES:
        pair, counts, objectives = {}, set(), []
        for implementation in ("rust-parallel", "julia"):
            paths = sorted((RESULTS / cohort).glob(f"{implementation}-{case}-*.json"))
            records = [json.loads(path.read_text(encoding="utf-8")) for path in paths]
            if not records:
                # Unfinished run: shown as "pending" on the slides.
                pair[implementation] = None
                continue
            for record in records:
                solve = record["gurobi_solve"]
                if (record["repeat"] != 1 or record["duckdb_version"] != "v1.4.4"
                        or record["duckdb_threads"] != 1 or solve["threads"] != 8
                        or solve["method"] != "barrier" or solve["crossover"] != 0
                        or solve["status"].lower() != "optimal"):
                    raise ValueError(f"Unexpected Gurobi benchmark configuration: {case}/{implementation}")
                if implementation == "rust-parallel" and record["build_threads"] != 8:
                    raise ValueError("Unexpected Rust worker count")
                if set(record["stages"]) != set(mapped):
                    raise ValueError("Gurobi chart grouping must cover every measured stage")
                if any(not math.isfinite(v) or v < 0 for v in record["stages"].values()):
                    raise ValueError("Invalid stage time")
                if not math.isclose(sum(record["stages"].values()), record["wall_seconds"], abs_tol=1e-9):
                    raise ValueError("Stage times do not sum to measured wall time")
                counts.add(tuple(record[key] for key in (
                    "variables", "integer_variables", "constraints", "nonzeros")))
                objectives.append(solve["objective"])
            grouped = {
                name: statistics.median(sum(r["stages"][s] for s in stages) for r in records)
                for name, stages in GUROBI_STAGE_GROUPS.items()
            }
            wall = statistics.median(r["wall_seconds"] for r in records)
            median = lambda key: statistics.median(r["gurobi_solve"][key] for r in records)
            pair[implementation] = {
                "stages": grouped, "wall": wall, "samples": len(records),
                "run": wall - sum(grouped[name] for name in GUROBI_DIAGNOSTICS),
                "build_gb": statistics.median(r["peak_memory_bytes_after_build"] for r in records) / 1e9,
                "solve_gb": median("peak_memory_bytes_after_solve") / 1e9,
                "final_gb": statistics.median(r["peak_memory_bytes"] for r in records) / 1e9,
                "objective": median("objective"),
                "iterations": median("barrier_iterations"),
                "records": records,
            }
        if len(counts) != 1:
            raise ValueError(f"Model counts differ or are missing for {case}")
        spread = (max(objectives) - min(objectives)) / abs(min(objectives)) if len(objectives) > 1 else None
        if spread is not None and spread > 1e-4:
            raise ValueError(f"Gurobi objectives differ for {case}")
        groups[label] = {"case": case, "counts": list(counts.pop()), "objective_spread": spread,
                         "implementations": pair}
    return groups


def scientific(value):
    if value == 0:
        return "0"
    exponent = math.floor(math.log10(value))
    return rf"${value / 10 ** exponent:.1f}\times10^{{{exponent}}}$"


def nice_axis(value):
    """Axis maximum and ticks: about 4-6 round steps that cover the value with headroom."""
    target = value * 1.28
    for step in [5, 10, 20, 25, 50, 100, 200, 250, 300, 500, 600, 900, 1000, 1200, 1800, 2400, 3000, 3600]:
        if target / step <= 6:
            maximum = math.ceil(target / step) * step
            return maximum, list(range(0, maximum + 1, step))
    raise ValueError("Axis too large")


def legend_table(name, notes):
    legend = [r"{\fontsize{6.1}{6.9}\selectfont\begin{tabularx}{\textwidth}{@{}l >{\raggedright\arraybackslash}X l >{\raggedright\arraybackslash}X@{}}"]
    for index in range(0, len(notes), 2):
        cells = []
        for stage, text in notes[index:index + 2]:
            cells += [rf"\textcolor{{{COLORS[stage]}}}{{\rule{{2mm}}{{2mm}}}}\,\textbf{{{stage}}}", text]
        cells += [""] * (4 - len(cells))
        legend.append(" & ".join(cells) + r" \\[0.3mm]")
    legend.append(r"\end{tabularx}}")
    (OUTPUT / f"{name}.tex").write_text("\n".join(legend) + "\n", encoding="ascii")


def generate_gurobi(groups):
    model_rows, summary_rows, memory_rows, detail_frames = [], [], [], []
    impls = ("rust-parallel", "julia")
    pending = r"\textit{pending}"
    for label, group in groups.items():
        variables, integers, constraints, nonzeros = group["counts"]
        rust, julia = group["implementations"]["rust-parallel"], group["implementations"]["julia"]
        both = rust is not None and julia is not None
        minutes = label != "Small"
        objective = lambda data: f"{data['objective']:,.0f}" if data else pending
        spread = scientific(group["objective_spread"]) if group["objective_spread"] is not None else pending
        model_rows.append(
            rf"{label} & {GUROBI_CASE_DESCRIPTIONS[label]} & {variables / 1e6:.1f}M & {constraints / 1e6:.1f}M & "
            rf"{nonzeros / 1e6:.1f}M & {objective(rust)} & {objective(julia)} & {spread} \\")
        run = lambda data: minutes_cell(data["run"], minutes) if data else pending
        solve = lambda data: f"{data['stages']['Gurobi solve']:,.0f}" if data else "?"
        ram = lambda data: f"{data['final_gb']:.1f}" if data else "?"
        speedup = (rf"\textcolor{{SaveGreen}}{{\textbf{{{julia['run'] / rust['run']:.1f}$\times$}}}}"
                   if both else pending)
        saving = (rf"\textcolor{{SaveGreen}}{{\textbf{{{julia['final_gb'] - rust['final_gb']:.1f} GB "
                  rf"({(1 - rust['final_gb'] / julia['final_gb']) * 100:.0f}\%)}}}}" if both else pending)
        summary_rows.append(
            rf"{label} & {run(rust)} & {run(julia)} & {speedup} & {solve(rust)} / {solve(julia)} s & "
            rf"{ram(rust)} / {ram(julia)} GB & {saving} \\")
        maximum, ticks = nice_axis(max(data["run"] for data in (rust, julia) if data))
        stages = lambda data: ({k: v for k, v in data["stages"].items() if k not in GUROBI_DIAGNOSTICS}
                               if data else None)
        chart(f"gurobi-{label.lower()}-stages", [
            (MAIN_NAMES["rust-parallel"], stages(rust)), (MAIN_NAMES["julia"], stages(julia)),
        ], maximum, ticks, "seconds" + (" (1 min = 60 s)" if minutes else ""), minutes=minutes,
              show_legend=False)
        if memory_rows:
            memory_rows.append(None)
        for impl in impls:
            data = group["implementations"][impl]
            memory_rows.append((f"{label}: {MAIN_NAMES[impl]}", {impl: data["final_gb"]} if data else None))
        pair = group["implementations"]
        first = next(data for data in (rust, julia) if data)
        stage_names = list(first["records"][0]["stages"])
        cell = lambda impl, stage: (
            f'{statistics.median(r["stages"][stage] for r in pair[impl]["records"]):.3f}'
            if pair[impl] else "--")
        rows = [stage.replace("_", r"\_") + " & " + " & ".join(cell(impl, stage) for impl in impls) + r" \\"
                for stage in stage_names]
        detail_frames.append(
            rf"\begin{{frame}}{{With Gurobi, {label.lower()}: all measured stage times}}"
            + "\n" + r"\framesubtitle{Seconds; disjoint stages sum to full process wall time (audit included)}"
            + "\n" + r"\fontsize{6.3}{7.0}\selectfont\renewcommand{\arraystretch}{0.95}"
            + "\n" + r"\begin{tabularx}{\textwidth}{X r r}\toprule"
            + "\n" + r"Stage & Tulipa\_RS & Tulipa.jl\\\midrule"
            + "\n" + "\n".join(rows)
            + "\n" + r"\midrule Full process & " + " & ".join(
                f'{pair[impl]["wall"]:.3f}' if pair[impl] else "pending" for impl in impls)
            + r"\\\bottomrule\end{tabularx}"
            + "\n" + r"\evidence{Source: Comparison/results/gurobi-cold and gurobi-small-15x2; also in gurobi-chart-data.csv.}"
            + "\n" + r"\end{frame}")
    top = max(value for row in memory_rows if row and row[1] for value in row[1].values())
    maximum, ticks = nice_axis(top)
    chart("gurobi-memory", memory_rows, maximum, ticks, "whole-process peak, decimal GB",
          legends=["rust-parallel", "julia"], spacing=0.4, segment_labels=False)
    write_table("gurobi-models", r"l l r r r r r r",
                r"Size & Rep.\ days & Variables & Constraints & Nonzeros & Objective Tulipa\_RS & "
                r"Objective Tulipa.jl & Rel.\ diff.", model_rows)
    write_table("gurobi-summary", r"l r r r r r r",
                r"Size & Tulipa\_RS & Tulipa.jl & Speedup & Gurobi solve RS / jl & Peak RAM RS / jl & RAM saving",
                summary_rows)
    legend_table("gurobi-legend-notes", GUROBI_LEGEND_NOTES)
    (OUTPUT / "gurobi-stage-details.tex").write_text("\n".join(detail_frames) + "\n", encoding="ascii")
    with (OUTPUT / "gurobi-chart-data.csv").open("w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["case", "implementation", "samples", "metric", "value", "unit"])
        for group in groups.values():
            for impl, data in group["implementations"].items():
                if data is None:
                    continue
                for stage, value in data["stages"].items():
                    writer.writerow([group["case"], impl, data["samples"], stage, value, "seconds"])
                writer.writerow([group["case"], impl, data["samples"], "run_excluding_audit",
                                 data["run"], "seconds"])
                for key in ("build_gb", "solve_gb", "final_gb"):
                    writer.writerow([group["case"], impl, data["samples"], key, data[key], "GB"])
                writer.writerow([group["case"], impl, data["samples"], "objective", data["objective"], ""])
                writer.writerow([group["case"], impl, data["samples"], "barrier_iterations",
                                 data["iterations"], ""])


def seconds_label(value, minutes):
    text = f"{value:,.1f} s" if value >= 10 else f"{value:.2f} s"
    return text + (f" ({value / 60:.1f} min)" if minutes else "")


def chart(name, rows, maximum, ticks, unit="seconds", legends=None, spacing=0.65,
          minutes=False, percent=False, width=9.0, show_legend=True, segment_labels=True):
    """Draw stacked vector bars on one labelled linear axis."""
    height = 0.32
    positions, y = [], 0.0
    for row in rows:
        if row is None:
            y -= spacing * 0.6
            continue
        positions.append(y)
        y -= spacing
    top = -positions[-1]
    positions = [top + value for value in positions]
    rows = [row for row in rows if row is not None]
    lines = [r"\begin{tikzpicture}[x=1cm,y=1cm]"]
    for tick in ticks:
        x = tick / maximum * width
        lines += [
            rf"\draw[TNOink!10] ({x:.5f},-0.25) -- ({x:.5f},{top + .25:.5f});",
            rf"\node[font=\scriptsize,text=TNOmuted,anchor=north] at ({x:.5f},-0.25) {{{tick:g}}};",
        ]
    lines.append(
        rf"\node[font=\scriptsize,text=TNOmuted,anchor=north east] at ({width:.5f},-0.57) {{{unit}}};"
    )
    for (label, parts), y in zip(rows, positions):
        lines.append(rf"\node[font=\scriptsize\bfseries,anchor=east] at (-.15,{y:.5f}) {{{label}}};")
        if parts is None:
            lines.append(
                rf"\node[font=\scriptsize\itshape,text=TNOmuted,anchor=west] at (0.05,{y:.5f}) "
                r"{pending: run still in progress};")
            continue
        offset = 0.0
        total = sum(parts.values())
        if total > maximum:
            raise ValueError(f"Chart axis too short: {name}")
        for stage, value in parts.items():
            segment = value / maximum * width
            lines.append(
                rf"\fill[{COLORS[stage]}] ({offset:.5f},{y-height/2:.5f}) "
                rf"rectangle ({offset+segment:.5f},{y+height/2:.5f});"
            )
            if segment_labels and segment >= 0.9:
                text = "white" if stage in ("Assembly", "JIT", "Audit", "rust", "rust-parallel",
                                                  "Gurobi solve", "Save solution", "CSV export") else "TNOink"
                lines.append(
                    rf"\node[font=\scriptsize\bfseries,text={text}] at "
                    rf"({offset+segment/2:.5f},{y:.5f}) {{{value:.1f}}};"
                )
            offset += segment
        if percent:
            total_text = ""
        elif unit.startswith("seconds"):
            total_text = seconds_label(total, minutes)
        else:
            total_text = f"{total:.2f}"
        lines.append(
            rf"\node[font=\scriptsize\bfseries,text=TNOblue,anchor=west] at "
            rf"({offset+.10:.5f},{y:.5f}) {{{total_text}}};"
        )
    lines.append(r"\end{tikzpicture}")
    legends = legends or list(dict.fromkeys(stage for _, parts in rows for stage in parts or {}))
    if not show_legend:
        legends = []
    lines.append(r"\par\vspace{1mm}{\scriptsize")
    for index, stage in enumerate(legends):
        if index and index % 7 == 0:
            lines.append(r"\par\vspace{1mm}")
        display = MAIN_NAMES.get(stage, DISPLAY_NAMES.get(stage, stage))
        lines.append(rf"\textcolor{{{COLORS[stage]}}}{{\rule{{2.4mm}}{{2.4mm}}}}\, {display}\hspace{{2mm}}")
    lines.append("}")
    (OUTPUT / f"{name}.tex").write_text("\n".join(lines) + "\n", encoding="ascii")


def run_stages(data):
    return {stage: value for stage, value in data["stages"].items() if stage not in DIAGNOSTICS}


def minutes_cell(value, minutes):
    return seconds_label(value, False) + (rf" \scriptsize({value / 60:.1f} min)" if minutes else "")


def generate(groups):
    size_rows, headline_rows, worker_rows, memory_rows, diagnostics_rows, detail_frames = [], [], [], [], [], []
    worker_chart = []
    for label, _, _, maximum, ticks in CASES:
        group = groups[label]
        pair = group["implementations"]
        variables, integers, constraints, nonzeros = group["counts"]
        rust8, julia, rust1 = pair["rust-parallel"], pair["julia"], pair["rust"]
        minutes = label != "Small"
        size_rows.append(
            rf"{label} & {CASE_DESCRIPTIONS[label]} & {variables:,} & {constraints:,} & {nonzeros:,} & {integers:,} \\"
        )
        headline_rows.append(
            rf"{label} & {minutes_cell(rust8['run'], minutes)} & {minutes_cell(julia['run'], minutes)} & "
            rf"\textcolor{{SaveGreen}}{{\textbf{{{julia['run'] / rust8['run']:.1f}$\times$}}}} & "
            rf"{rust8['build_gb']:.1f} / {julia['build_gb']:.1f} GB & "
            rf"\textcolor{{SaveGreen}}{{\textbf{{{julia['build_gb'] - rust8['build_gb']:.1f} GB "
            rf"({(1 - rust8['build_gb'] / julia['build_gb']) * 100:.0f}\%)}}}} \\"
        )
        worker_rows.append(
            rf"{label} & {seconds_label(rust1['run'], False)} & {seconds_label(rust8['run'], False)} & "
            rf"\textbf{{{rust1['run'] / rust8['run']:.2f}$\times$}} & "
            rf"{rust1['stages']['Assembly']:.1f} / {rust8['stages']['Assembly']:.1f} & "
            rf"{rust1['build_gb']:.2f} / {rust8['build_gb']:.2f} \\"
        )
        if label != "Small":
            worker_chart += [(f"{label}: 1 worker", run_stages(rust1)), (f"{label}: 8 workers", run_stages(rust8))]
        diagnostics_rows.append(
            rf"{label} & {rust1['stages']['Gurobi load']:.1f} & {julia['stages']['Audit']:.1f} & "
            rf"{julia['stages']['JIT']:.1f} \\"
        )
        chart(f"{label.lower()}-stages", [
            (MAIN_NAMES["rust-parallel"], run_stages(rust8)), (MAIN_NAMES["julia"], run_stages(julia)),
        ], maximum, ticks, "seconds" + (" (1 min = 60 s)" if minutes else ""), minutes=minutes,
              show_legend=False)
        if memory_rows:
            memory_rows.append(None)
        for impl in ("rust-parallel", "julia"):
            memory_rows.append((f"{label}: {MAIN_NAMES[impl]}", {impl: pair[impl]["build_gb"]}))
        stage_rows = [
            stage.replace("_", r"\_") + " & "
            + " & ".join(f'{statistics.median(r["stages"][stage] for r in pair[impl]["records"]):.3f}'
                         for impl in IMPLEMENTATIONS) + r" \\"
            for stage in pair["rust"]["records"][0]["stages"]
        ]
        detail_frames.append(
            rf"\begin{{frame}}{{{label}: all measured stage times}}"
            + "\n" + r"\framesubtitle{Seconds; disjoint stages sum to full process wall time (diagnostics included)}"
            + "\n" + r"\fontsize{6.5}{7.3}\selectfont\renewcommand{\arraystretch}{0.98}"
            + "\n" + r"\begin{tabularx}{\textwidth}{X r r r}\toprule"
            + "\n" + r"Stage & Rust 1 worker & Rust 8 workers & Julia\\\midrule"
            + "\n" + "\n".join(stage_rows)
            + "\n" + r"\midrule Full process & "
            + " & ".join(f'{pair[impl]["wall"]:.3f}' for impl in IMPLEMENTATIONS)
            + r"\\\bottomrule\end{tabularx}"
            + "\n" + r"\evidence{Detailed values are also available in the combined wide/long CSV exports.}"
            + "\n" + r"\end{frame}"
        )
    chart("workers-stages", worker_chart, 175, [0, 25, 50, 75, 100, 125, 150, 175], "seconds",
          spacing=0.42, show_legend=False)
    chart("memory", memory_rows, 46, [0, 10, 20, 30, 40],
          "peak through build, decimal GB", legends=["rust-parallel", "julia"], spacing=0.4,
          segment_labels=False)
    write_table("model-sizes", r"l l r r r r",
                r"Size & Dataset & Variables & Constraints & Nonzeros & Integer vars", size_rows)
    write_table("summary-table", r"l r r r r r",
                r"Size & Tulipa\_RS & Tulipa.jl & Speedup & RAM Tulipa\_RS / Tulipa.jl & RAM saving",
                headline_rows)
    write_table("workers-table", r"l r r r r r",
                r"Size & Rust 1 worker & Rust 8 workers & Speedup & Assembly 1 / 8 (s) & RAM 1 / 8 (GB)",
                worker_rows)
    write_table("diagnostics-table", r"l r r r",
                r"Size & Gurobi load, Rust 1 worker (s) & Audit, Julia (s) & JIT, Julia (s)", diagnostics_rows)
    legend = [r"{\fontsize{6.3}{7.2}\selectfont\begin{tabularx}{\textwidth}{@{}l >{\raggedright\arraybackslash}X l >{\raggedright\arraybackslash}X@{}}"]
    for index in range(0, len(LEGEND_NOTES), 2):
        cells = []
        for stage, text in LEGEND_NOTES[index:index + 2]:
            cells += [rf"\textcolor{{{COLORS[stage]}}}{{\rule{{2mm}}{{2mm}}}}\,\textbf{{{stage}}}", text]
        cells += [""] * (4 - len(cells))
        legend.append(" & ".join(cells) + r" \\[0.4mm]")
    legend.append(r"\end{tabularx}}")
    (OUTPUT / "legend-notes.tex").write_text("\n".join(legend) + "\n", encoding="ascii")
    memory_table = [
        f'{label} & {DISPLAY_NAMES[impl]} & {g["implementations"][impl]["build_gb"]:.3f} & '
        f'{g["implementations"][impl]["final_gb"]:.3f}' + r" \\"
        for label, g in groups.items() for impl in IMPLEMENTATIONS
    ]
    write_table("memory-table", r"l X r r", r"Size & Implementation & Through build & Whole process",
                memory_table)
    (OUTPUT / "stage-details.tex").write_text("\n".join(detail_frames) + "\n", encoding="ascii")
    (OUTPUT / "analysis.json").write_text(json.dumps(groups, indent=2) + "\n", encoding="utf-8")
    with (OUTPUT / "chart-data.csv").open("w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["case", "implementation", "samples", "metric", "value", "unit"])
        for label, group in groups.items():
            for impl, data in group["implementations"].items():
                for stage, value in data["stages"].items():
                    writer.writerow([group["case"], impl, data["samples"], stage, value, "seconds"])
                writer.writerow([group["case"], impl, data["samples"], "run_excluding_diagnostics",
                                 data["run"], "seconds"])
                for key in ("build_gb", "final_gb"):
                    writer.writerow([group["case"], impl, data["samples"], key, data[key], "GB"])


def write_table(name, columns, header, rows):
    environment = "tabularx" if "X" in columns else "tabular"
    width = r"{\textwidth}" if environment == "tabularx" else ""
    (OUTPUT / f"{name}.tex").write_text(
        rf"\begin{{{environment}}}{width}{{{columns}}}\toprule" + "\n"
        + header + r"\\\midrule" + "\n" + "\n".join(rows) + "\n"
        + rf"\bottomrule\end{{{environment}}}" + "\n", encoding="ascii")


def main():
    if not (DECK / "beamerthemeTNO.sty").exists():
        raise FileNotFoundError("Clone TNO-Slide-Template into the workspace first")
    OUTPUT.mkdir(exist_ok=True)
    generate(read_groups())
    generate_gurobi(read_gurobi_groups())
    engine = shutil.which("lualatex")
    if engine is None:
        raise FileNotFoundError("LuaLaTeX is required for the supplied TNO fonts")
    decks = [
        ("rust-vs-julia", "comparison.tex", "reserved.tex"),
        ("rust-vs-julia-gurobi", "gurobi-comparison.tex", "gurobi-reserved.tex"),
    ]
    for name, slides, reserved in decks:
        shutil.copyfile(SOURCES / f"{name}.tex", DECK / f"{name}.tex")
        shutil.copyfile(SOURCES / slides, DECK / "slides" / f"{name}.tex")
        shutil.copyfile(SOURCES / reserved, DECK / "slides" / f"{name}-reserved.tex")
        for _ in range(2):
            subprocess.run(
                [engine, "-interaction=nonstopmode", "-halt-on-error", f"{name}.tex"],
                cwd=DECK, check=True,
            )
        log = (DECK / f"{name}.log").read_text(encoding="utf-8", errors="replace")
        if "Overfull " in log or "Missing character:" in log:
            raise RuntimeError(f"Presentation has overflow or missing glyphs; inspect {name}.log")
        shutil.copyfile(DECK / f"{name}.pdf", ROOT / "Comparison" / f"{name}.pdf")
        print(f"Export: {ROOT / 'Comparison' / f'{name}.pdf'}")
    shutil.copyfile(OUTPUT / "chart-data.csv", RESULTS / "slide-chart-data.csv")
    shutil.copyfile(OUTPUT / "gurobi-chart-data.csv", RESULTS / "gurobi-chart-data.csv")


if __name__ == "__main__":
    main()
