"""Build the Tulipa_Rust vs TulipaEnergyModel.jl deck and the README infographic.

Multi-year cases: milestone years 2030, 2040 and 2050 with 10 / 30 / 100 / 365
representative days per year (Small / Medium / Large / Huge).
- End to end with Gurobi (build, solve, save, export): Comparison/results/multiyear-gurobi
  and multiyear-gurobi-huge.
- Model building only: Comparison/results/multiyear-final and multiyear-huge-final.
Tulipa_Rust is the Rust port with 8 build workers. Checks that both implementations
build identical models and reach the same optimum, writes TikZ charts and tables to
TNO-Slide-Template/generated, compiles rust-vs-julia-gurobi.tex with LuaLaTeX, exports
the PDF to Comparison/ and writes docs/assets/benchmark-highlights.svg from the huge case.
"""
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
INFOGRAPHIC = ROOT / "docs" / "assets" / "benchmark-highlights.svg"
NAME = "rust-vs-julia-gurobi"
YEARS = (2030, 2040, 2050)

# label, case, representative days per year, end-to-end folder, model-building folder
CASES = [
    ("Small", "EU-MY-10rd", 10, "multiyear-gurobi", "multiyear-final"),
    ("Medium", "EU-MY-30rd", 30, "multiyear-gurobi", "multiyear-final"),
    ("Large", "EU-MY-100rd", 100, "multiyear-gurobi", "multiyear-final"),
    ("Huge", "EU-MY-365rd", 365, "multiyear-gurobi-huge", "multiyear-huge-final"),
]
IMPLEMENTATIONS = ("rust-parallel", "julia")
MAIN_NAMES = {"rust-parallel": r"Tulipa\_Rust", "julia": "TulipEnergyModel.jl"}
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
    "To Gurobi": ["gurobi_environment", "gurobi_load"],
    "Gurobi solve": ["solver"],
    "Save solution": ["solution_retrieval_and_save"],
    "CSV export": ["export_solution"],
    "Other": ["other_process"],
}
ALL_STAGES = {stage for stages in STAGE_GROUPS.values() for stage in stages}
SOLVE_GROUPS = ("To Gurobi", "Gurobi solve", "Save solution", "CSV export")
# The Julia JuMP counting audit is a benchmark-only check, not part of a Tulipa run.
DIAGNOSTICS = ("Audit",)
LEGEND_NOTES = [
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
    "Audit": "StageTeal", "Other": "TNOink!20",
    "rust-parallel": "StageTeal", "julia": "TNOorange",
    "To Gurobi": "StageRed!45", "Gurobi solve": "StageRed", "Save solution": "StageTeal",
    "CSV export": "TNOink!60",
}
WHITE_TEXT = ("Assembly", "JIT", "rust-parallel", "Gurobi solve", "Save solution", "CSV export")


def load(folder, implementation, case):
    paths = sorted((RESULTS / folder).glob(f"{implementation}-{case}-*.json"))
    records = []
    for path in paths:
        record = json.loads(path.read_text(encoding="utf-8"))
        record["_file"] = str(path.relative_to(ROOT)).replace("\\", "/")
        records.append(record)
    return records


def check_record(record, label):
    if record["repeat"] != 1 or record["duckdb_version"] != "v1.4.4" or record["duckdb_threads"] != 1:
        raise RuntimeError(f"Unmatched DuckDB settings or repeat count: {label}")
    if label.endswith("rust-parallel") and record.get("build_threads") != 8:
        raise RuntimeError(f"Wrong Rust worker count: {label}")
    if set(record["stages"]) != ALL_STAGES:
        raise RuntimeError(f"Chart grouping does not cover every measured stage: {label}")
    if any(not math.isfinite(v) or v < 0 for v in record["stages"].values()):
        raise RuntimeError(f"Invalid stage time: {label}")
    if not math.isclose(sum(record["stages"].values()), record["wall_seconds"], rel_tol=1e-9, abs_tol=1e-9):
        raise RuntimeError(f"Stage times do not add up to wall time: {label}")


def summarise(records):
    median = statistics.median
    stages = {name: median([sum(r["stages"][s] for s in group) for r in records])
              for name, group in STAGE_GROUPS.items()}
    wall = median([r["wall_seconds"] for r in records])
    data = {
        "samples": len(records), "stages": stages, "wall": wall,
        "run": median([r["wall_seconds"] - r["stages"]["audit"] for r in records]),
        "build_gb": median([r["peak_memory_bytes_after_build"] / 1e9 for r in records]),
        "final_gb": median([r["peak_memory_bytes"] / 1e9 for r in records]),
        "files": [r["_file"] for r in records],
        "raw": {s: median([r["stages"][s] for r in records]) for s in records[0]["stages"]},
    }
    if "gurobi_solve" in records[0]:
        solve = lambda key: median([r["gurobi_solve"][key] for r in records])
        data.update(objective=solve("objective"), iterations=solve("barrier_iterations"),
                    solve_gb=solve("peak_memory_bytes_after_solve") / 1e9)
    return data


def read_case(folder, case, gurobi=False, allow_pending=False):
    """Median stage groups per implementation; None for an unfinished run when allowed."""
    data, counts, objectives = {}, set(), []
    for implementation in IMPLEMENTATIONS:
        records = load(folder, implementation, case)
        if not records:
            if allow_pending:
                data[implementation] = None
                continue
            raise RuntimeError(f"Missing results for {case}/{implementation} in {folder}")
        for record in records:
            label = f"{case}/{implementation}"
            check_record(record, label)
            if gurobi:
                solve = record["gurobi_solve"]
                if (solve["threads"] != 8 or solve["method"] != "barrier" or solve["crossover"] != 0
                        or solve["status"].lower() != "optimal"):
                    raise RuntimeError(f"Unexpected Gurobi configuration: {label}")
                objectives.append(solve["objective"])
            elif any(record["stages"][s] for g in SOLVE_GROUPS for s in STAGE_GROUPS[g]):
                raise RuntimeError(f"Model-building run contains solver stages: {label}")
            counts.add((record["variables"], record["constraints"], record["nonzeros"]))
        data[implementation] = summarise(records)
    if not counts and allow_pending:
        return {"case": case, "counts": None, "objective_spread": None, "implementations": data}
    if len(counts) != 1:
        raise RuntimeError(f"Implementations built different models for {case}: {counts}")
    spread = None
    if len(objectives) > 1:
        spread = (max(objectives) - min(objectives)) / abs(min(objectives))
        if spread > 1e-4:
            raise RuntimeError(f"Gurobi objectives differ for {case}")
    return {"case": case, "counts": counts.pop(), "objective_spread": spread, "implementations": data}


def read_all():
    groups = {}
    for label, case, days, e2e_folder, build_folder in CASES:
        e2e = read_case(e2e_folder, case, gurobi=True, allow_pending=True)
        build = read_case(build_folder, case)
        if e2e["counts"] not in (None, build["counts"]):
            raise RuntimeError(f"End-to-end and model-building runs differ in size for {case}")
        groups[label] = {"days": days, "e2e": e2e, "build": build}
    return groups


def scientific(value):
    if value == 0:
        return "0"
    exponent = math.floor(math.log10(value))
    return rf"${value / 10 ** exponent:.1f}\times10^{{{exponent}}}$"


def nice_axis(value):
    """Axis maximum and ticks: about 4-6 round steps that cover the value with headroom."""
    target = value * 1.28
    for step in [5, 10, 20, 25, 50, 100, 200, 250, 300, 500, 600, 900, 1000, 1200, 1800, 2400, 3000,
                 3600, 5400, 7200, 10800, 14400]:
        if target / step <= 6:
            maximum = math.ceil(target / step) * step
            return maximum, list(range(0, maximum + 1, step))
    raise ValueError("Axis too large")


def seconds_label(value, minutes):
    text = f"{value:,.1f} s" if value >= 10 else f"{value:.2f} s"
    if minutes:
        text += f" ({value / 3600:.1f} h)" if value >= 5400 else f" ({value / 60:.1f} min)"
    return text


def minutes_cell(value, minutes):
    if not minutes:
        return seconds_label(value, False)
    extra = f"{value / 3600:.1f} h" if value >= 5400 else f"{value / 60:.1f} min"
    return seconds_label(value, False) + rf" \scriptsize({extra})"


def chart(name, rows, maximum, ticks, unit="seconds", legends=None, spacing=0.65,
          minutes=False, width=9.0, show_legend=True, segment_labels=True):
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
        rf"\node[font=\scriptsize,text=TNOmuted,anchor=north east] at ({width:.5f},-0.57) {{{unit}}};")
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
            if segment <= 0:
                continue
            lines.append(
                rf"\fill[{COLORS[stage]}] ({offset:.5f},{y-height/2:.5f}) "
                rf"rectangle ({offset+segment:.5f},{y+height/2:.5f});")
            text_value = f"{value:.0f}" if value >= 100 else f"{value:.1f}"
            if segment_labels and segment >= 0.25 + 0.13 * len(text_value):
                text = "white" if stage in WHITE_TEXT else "TNOink"
                lines.append(
                    rf"\node[font=\scriptsize\bfseries,text={text}] at "
                    rf"({offset+segment/2:.5f},{y:.5f}) {{{text_value}}};")
            offset += segment
        total_text = seconds_label(total, minutes) if unit.startswith("seconds") else f"{total:.1f}"
        lines.append(
            rf"\node[font=\scriptsize\bfseries,text=TNOblue,anchor=west] at "
            rf"({offset+.10:.5f},{y:.5f}) {{{total_text}}};")
    lines.append(r"\end{tikzpicture}")
    legends = (legends or []) if show_legend else []
    lines.append(r"\par\vspace{1mm}{\scriptsize")
    for stage in legends:
        display = MAIN_NAMES.get(stage, stage)
        lines.append(rf"\textcolor{{{COLORS[stage]}}}{{\rule{{2.4mm}}{{2.4mm}}}}\, {display}\hspace{{2mm}}")
    lines.append("}")
    (OUTPUT / f"{name}.tex").write_text("\n".join(lines) + "\n", encoding="ascii")


def write_table(name, columns, header, rows):
    environment = "tabularx" if "X" in columns else "tabular"
    width = r"{\textwidth}" if environment == "tabularx" else ""
    (OUTPUT / f"{name}.tex").write_text(
        rf"\begin{{{environment}}}{width}{{{columns}}}\toprule" + "\n"
        + header + r"\\\midrule" + "\n" + "\n".join(rows) + "\n"
        + rf"\bottomrule\end{{{environment}}}" + "\n", encoding="ascii")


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


def green(text):
    return rf"\textcolor{{SaveGreen}}{{\textbf{{{text}}}}}"


def span(values, fmt):
    low, high = min(values), max(values)
    return fmt(low) if fmt(low) == fmt(high) else f"{fmt(low)}--{fmt(high)}"


def generate(groups):
    model_rows, build_rows, summary_rows, memory_rows, frames, details = [], [], [], [], [], []
    pending = r"\textit{pending}"
    for label, group in groups.items():
        e2e, build, days = group["e2e"], group["build"], group["days"]
        variables, constraints, nonzeros = build["counts"]
        rust, julia = e2e["implementations"]["rust-parallel"], e2e["implementations"]["julia"]
        brs, bjl = build["implementations"]["rust-parallel"], build["implementations"]["julia"]
        both = rust is not None and julia is not None
        minutes = label != "Small"
        objective = lambda data: f"{data['objective'] / 1e6:,.2f}M" if data else pending
        spread = scientific(e2e["objective_spread"]) if e2e["objective_spread"] is not None else pending
        model_rows.append(
            rf"{label} & {days} & {3 * days:,} & {variables / 1e6:.1f}M & {constraints / 1e6:.1f}M & "
            rf"{nonzeros / 1e6:.1f}M & {objective(rust)} & {objective(julia)} & {spread} \\")
        build_speed = green(f"{bjl['run'] / brs['run']:.1f}$\\times$")
        build_saving = green(f"{bjl['build_gb'] - brs['build_gb']:.1f} GB "
                             f"({(1 - brs['build_gb'] / bjl['build_gb']) * 100:.0f}\\%)")
        build_rows.append(
            rf"{label} & {minutes_cell(brs['run'], minutes)} & {minutes_cell(bjl['run'], minutes)} & "
            rf"{build_speed} & {brs['build_gb']:.1f} / {bjl['build_gb']:.1f} GB & {build_saving} \\")
        run = lambda data: minutes_cell(data["run"], minutes) if data else pending
        solve = lambda data: f"{data['stages']['Gurobi solve']:,.0f}" if data else "?"
        ram = lambda data: f"{data['final_gb']:.1f}" if data else "?"
        speedup = green(f"{julia['run'] / rust['run']:.1f}$\\times$") if both else pending
        saving = (green(f"{julia['final_gb'] - rust['final_gb']:.1f} GB "
                        f"({(1 - rust['final_gb'] / julia['final_gb']) * 100:.0f}\\%)") if both else pending)
        summary_rows.append(
            rf"{label} & {run(rust)} & {run(julia)} & {speedup} & {solve(rust)} / {solve(julia)} s & "
            rf"{ram(rust)} / {ram(julia)} GB & {saving} \\")

        stages = lambda data: ({k: v for k, v in data["stages"].items() if k not in DIAGNOSTICS}
                               if data else None)
        maximum, ticks = nice_axis(max([d["run"] for d in (rust, julia) if d] or [1]))
        chart(f"gurobi-{label.lower()}-stages",
              [(MAIN_NAMES["rust-parallel"], stages(rust)), (MAIN_NAMES["julia"], stages(julia))],
              maximum, ticks, "seconds" + (" (1 min = 60 s, 1 h = 3600 s)" if minutes else ""),
              minutes=minutes, show_legend=False)
        frames.append(
            rf"\begin{{frame}}{{{label}: where the time goes}}" + "\n"
            + rf"\framesubtitle{{{days} rep.\ days/year $\times$ 3 years | {variables / 1e6:.1f}M variables / "
              rf"{constraints / 1e6:.1f}M constraints / {nonzeros / 1e6:.1f}M nonzeros | seconds}}" + "\n"
            + rf"\centering\input{{generated/gurobi-{label.lower()}-stages}}" + "\n"
            + r"\par\raggedright\vspace{1mm}" + "\n" + r"\input{generated/gurobi-legend-notes}" + "\n"
            + r"\end{frame}")

        if memory_rows:
            memory_rows.append(None)
        for impl in IMPLEMENTATIONS:
            data = e2e["implementations"][impl]
            memory_rows.append((f"{label}: {MAIN_NAMES[impl]}", {impl: data["final_gb"]} if data else None))

        cell = lambda impl, stage: (f"{e2e['implementations'][impl]['raw'][stage]:.3f}"
                                    if e2e["implementations"][impl] else "--")
        rows = [stage.replace("_", r"\_") + " & " + " & ".join(cell(i, stage) for i in IMPLEMENTATIONS) + r" \\"
                for stage in STAGE_ORDER]
        details.append(
            rf"\begin{{frame}}{{{label}: all measured stage times, end to end with Gurobi}}" + "\n"
            + r"\framesubtitle{Seconds; disjoint stages sum to full process wall time (audit included)}" + "\n"
            + r"\fontsize{6.3}{7.0}\selectfont\renewcommand{\arraystretch}{0.95}" + "\n"
            + r"\begin{tabularx}{\textwidth}{X r r}\toprule" + "\n"
            + r"Stage & Tulipa\_Rust & TulipEnergyModel.jl\\\midrule" + "\n" + "\n".join(rows) + "\n"
            + r"\midrule Full process & " + " & ".join(
                f"{e2e['implementations'][i]['wall']:.3f}" if e2e["implementations"][i] else "pending"
                for i in IMPLEMENTATIONS)
            + r"\\\bottomrule\end{tabularx}" + "\n"
            + rf"\evidence{{Source: Comparison/results/{CASES_BY_LABEL[label][3]}; also in gurobi-chart-data.csv.}}"
            + "\n" + r"\end{frame}")

    top = max(v for row in memory_rows if row and row[1] for v in row[1].values())
    maximum, ticks = nice_axis(top)
    chart("gurobi-memory", memory_rows, maximum, ticks, "whole-process peak, decimal GB",
          legends=list(IMPLEMENTATIONS), spacing=0.36, segment_labels=False)
    write_table("gurobi-models", r"l r r r r r r r r",
                r"Size & Rep.\ days/yr & Total & Variables & Constraints & Nonzeros & "
                r"Objective Tulipa\_Rust & Objective TulipEnergyModel.jl & Rel.\ diff.", model_rows)
    write_table("build-summary", r"l r r r r r",
                r"Size & Tulipa\_Rust & TulipEnergyModel.jl & Speedup & Build RAM Rust / jl & RAM saving",
                build_rows)
    write_table("gurobi-summary", r"l r r r r r r",
                r"Size & Tulipa\_Rust & TulipEnergyModel.jl & Speedup & Gurobi solve Rust / jl & "
                r"Peak RAM Rust / jl & RAM saving", summary_rows)
    legend_table("gurobi-legend-notes", LEGEND_NOTES)
    (OUTPUT / "gurobi-stage-frames.tex").write_text("\n".join(frames) + "\n", encoding="ascii")
    (OUTPUT / "gurobi-stage-details.tex").write_text("\n".join(details) + "\n", encoding="ascii")
    write_headlines(groups)
    write_csv(groups)


STAGE_ORDER = [s for stages in STAGE_GROUPS.values() for s in stages]
CASES_BY_LABEL = {case[0]: case for case in CASES}


def write_headlines(groups):
    """Macros with the headline ranges used in the static slide text."""
    build = [g["build"]["implementations"] for g in groups.values()]
    done = [g["e2e"]["implementations"] for g in groups.values()
            if all(g["e2e"]["implementations"].values())]
    times = lambda value: f"{value:.1f}"
    pct = lambda value: f"{value:.0f}"
    macros = {
        "BuildSpeedup": span([d["julia"]["run"] / d["rust-parallel"]["run"] for d in build], times),
        "BuildRam": span([100 * (1 - d["rust-parallel"]["build_gb"] / d["julia"]["build_gb"]) for d in build], pct),
        "EESpeedup": span([d["julia"]["run"] / d["rust-parallel"]["run"] for d in done], times) if done else "?",
        "EERam": span([100 * (1 - d["rust-parallel"]["final_gb"] / d["julia"]["final_gb"]) for d in done], pct)
                 if done else "?",
    }
    huge = groups["Huge"]
    hb, he = huge["build"]["implementations"], huge["e2e"]["implementations"]
    fmt_time = lambda s: f"{s / 3600:.1f} h" if s >= 5400 else f"{s / 60:.1f} min"
    macros.update(
        HugeBuildRs=fmt_time(hb["rust-parallel"]["run"]), HugeBuildJl=fmt_time(hb["julia"]["run"]),
        HugeVars=f"{huge['build']['counts'][0] / 1e6:.1f}",
        HugeEERs=fmt_time(he["rust-parallel"]["run"]) if he["rust-parallel"] else "?",
        HugeEEJl=fmt_time(he["julia"]["run"]) if he["julia"] else "?",
        HugeRamRs=f"{he['rust-parallel']['final_gb']:.0f}" if he["rust-parallel"] else "?",
        HugeRamJl=f"{he['julia']['final_gb']:.0f}" if he["julia"] else "?",
    )
    lines = [rf"\newcommand{{\{key}}}{{{value}}}" for key, value in macros.items()]
    (OUTPUT / "headlines.tex").write_text("\n".join(lines) + "\n", encoding="ascii")


def write_csv(groups):
    with (OUTPUT / "gurobi-chart-data.csv").open("w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["case", "mode", "implementation", "samples", "metric", "value", "unit"])
        for group in groups.values():
            for mode in ("build", "e2e"):
                entry = group[mode]
                for impl, data in entry["implementations"].items():
                    if data is None:
                        continue
                    row = lambda metric, value, unit: writer.writerow(
                        [entry["case"], mode, impl, data["samples"], metric, value, unit])
                    for stage, value in data["stages"].items():
                        row(stage, value, "seconds")
                    row("run_excluding_audit", data["run"], "seconds")
                    for key in ("build_gb", "solve_gb", "final_gb"):
                        if key in data:
                            row(key, data[key], "GB")
                    if "objective" in data:
                        row("objective", data["objective"], "")
                        row("barrier_iterations", data["iterations"], "")


def svg_bar(x, y, label, fraction, value_text, color, text_color, length=240, height=22, size=15):
    return (f'    <text x="{x}" y="{y + height - 6}" font-size="{size}" fill="{text_color}">{label}</text>\n'
            f'    <rect x="{x + 68}" y="{y}" width="{max(fraction * length, 2):.3f}" height="{height}" rx="4" fill="{color}"/>\n'
            f'    <text x="{x + 68 + length + 12}" y="{y + height - 6}" font-size="{size}" font-weight="600" '
            f'fill="{text_color}">{value_text}</text>\n')


def write_infographic(huge):
    build, e2e = huge["build"]["implementations"], huge["e2e"]["implementations"]
    brs, bjl, ers, ejl = build["rust-parallel"], build["julia"], e2e["rust-parallel"], e2e["julia"]
    if ers is None or ejl is None:
        print("Huge end-to-end run pending: infographic not updated")
        return
    variables, constraints, nonzeros = huge["build"]["counts"]
    build_speed, e2e_speed = bjl["run"] / brs["run"], ejl["run"] / ers["run"]
    ram_pct = 100 * (1 - ers["final_gb"] / ejl["final_gb"])
    fmt = lambda s: f"{s / 3600:.1f} h" if s >= 5400 else f"{s / 60:.1f} min"
    grey, green_fill, dark = "#64748b", "#059669", "#047857"
    title = (f"Huge multi-year case: {build_speed:.1f}x faster model building, "
             f"{e2e_speed:.1f}x faster including Gurobi solve, {ram_pct:.0f}% less peak RAM")
    desc = (f"EU model with milestone years 2030, 2040 and 2050 and 365 representative days per year "
            f"(1,095 in total): {variables / 1e6:.1f} million variables, {constraints / 1e6:.1f} million "
            f"constraints, {nonzeros / 1e6:.1f} million nonzeros. Model building (startup, imports, CSV loading, "
            f"validation and model construction, no solve): TulipEnergyModel.jl {fmt(bjl['run'])}, Tulipa_RS "
            f"{fmt(brs['run'])}. End to end including Gurobi transfer, solve, result saving and CSV export: "
            f"TulipEnergyModel.jl {fmt(ejl['run'])}, Tulipa_RS {fmt(ers['run'])}, excluding Julia's counting "
            f"audit. Full-run peak working set: TulipEnergyModel.jl {ejl['final_gb']:.1f} GB, Tulipa_RS "
            f"{ers['final_gb']:.1f} GB. Gurobi 13 used barrier with 8 threads and no crossover; Rust used 8 "
            f"build workers, Julia one thread, DuckDB one thread. One fresh-process run per version; results vary "
            f"by workload.")
    svg = f"""<svg xmlns="http://www.w3.org/2000/svg" width="960" height="528" viewBox="0 0 960 528" role="img" aria-labelledby="title description">
  <title id="title">{title}</title>
  <desc id="description">{desc}</desc>
  <rect width="960" height="528" rx="18" fill="#f1f5f9"/>
  <g font-family="Segoe UI, Arial, sans-serif">
    <text x="32" y="42" font-size="24" font-weight="700" fill="#0f172a">Faster model building. Less RAM.</text>
    <text x="32" y="67" font-size="15" fill="#475569">EU network | 2030, 2040, 2050 | 365 representative days per year | {variables / 1e6:.1f}M variables | {constraints / 1e6:.1f}M constraints</text>

    <rect x="24" y="90" width="444" height="262" rx="14" fill="#ecfdf5" stroke="#059669" stroke-width="2"/>
    <text x="48" y="151" font-size="56" font-weight="700" fill="{dark}">{build_speed:.1f}x</text>
    <text x="48" y="178" font-size="19" font-weight="700" fill="#0f172a">faster model building</text>
    <text x="48" y="202" font-size="14" fill="#475569">Startup, imports, CSV and validated model build</text>
{svg_bar(48, 232, "Julia", 1.0, fmt(bjl["run"]), grey, "#334155")}{svg_bar(48, 278, "Rust", brs["run"] / bjl["run"], fmt(brs["run"]), green_fill, dark)}    <text x="48" y="330" font-size="13" fill="#475569">No transfer, solve, result saving or export.</text>

    <rect x="492" y="90" width="444" height="262" rx="14" fill="#ffffff" stroke="#cbd5e1"/>
    <text x="516" y="151" font-size="36" font-weight="700" fill="#334155">{e2e_speed:.1f}x</text>
    <text x="516" y="178" font-size="18" font-weight="600" fill="#0f172a">faster end-to-end</text>
    <text x="516" y="202" font-size="14" fill="#475569">Including Gurobi solve time and saved results</text>
{svg_bar(516, 232, "Julia", 1.0, fmt(ejl["run"]), grey, "#334155")}{svg_bar(516, 278, "Rust", ers["run"] / ejl["run"], fmt(ers["run"]), green_fill, dark)}    <text x="516" y="330" font-size="13" fill="#475569">Includes model transfer and CSV export.</text>

    <rect x="24" y="368" width="912" height="84" rx="14" fill="#ffffff" stroke="#cbd5e1"/>
    <text x="48" y="423" font-size="36" font-weight="700" fill="{dark}">{ram_pct:.0f}%</text>
    <text x="160" y="405" font-size="18" font-weight="600" fill="#0f172a">less peak RAM for the full run</text>
    <text x="160" y="432" font-size="14" fill="#475569">Peak working set; includes Gurobi; decimal GB</text>
{svg_bar(536, 384, "Julia", 1.0, f"{ejl['final_gb']:.1f} GB", grey, "#334155", length=180, height=15, size=13)}{svg_bar(536, 418, "Rust", ers["final_gb"] / ejl["final_gb"], f"{ers['final_gb']:.1f} GB", green_fill, dark, length=180, height=15, size=13)}
    <text x="32" y="480" font-size="14" fill="#334155">Gurobi: barrier, 8 threads | Rust (Tulipa_RS): 8 build workers | Julia (TulipEnergyModel.jl): 1 thread</text>
    <text x="32" y="505" font-size="13" fill="#475569">One fresh-process run per version; 2030 and 2040 reuse the 2050 EU data. Julia counting audit excluded. Results vary.</text>
  </g>
</svg>
"""
    INFOGRAPHIC.write_text(svg, encoding="utf-8")


def main():
    if not (DECK / "beamerthemeTNO.sty").exists():
        raise FileNotFoundError("Clone TNO-Slide-Template into the workspace first")
    OUTPUT.mkdir(exist_ok=True)
    groups = read_all()
    generate(groups)
    engine = shutil.which("lualatex")
    if engine is None:
        raise FileNotFoundError("LuaLaTeX is required for the supplied TNO fonts")
    shutil.copyfile(SOURCES / f"{NAME}.tex", DECK / f"{NAME}.tex")
    shutil.copyfile(SOURCES / "gurobi-comparison.tex", DECK / "slides" / f"{NAME}.tex")
    shutil.copyfile(SOURCES / "gurobi-reserved.tex", DECK / "slides" / f"{NAME}-reserved.tex")
    for _ in range(2):
        subprocess.run([engine, "-interaction=nonstopmode", "-halt-on-error", f"{NAME}.tex"],
                       cwd=DECK, check=True, stdout=subprocess.DEVNULL)
    log = (DECK / f"{NAME}.log").read_text(encoding="utf-8", errors="replace")
    if "Overfull " in log or "Missing character:" in log:
        raise RuntimeError(f"Presentation has overflow or missing glyphs; inspect {NAME}.log")
    shutil.copyfile(DECK / f"{NAME}.pdf", ROOT / "Comparison" / f"{NAME}.pdf")
    shutil.copyfile(OUTPUT / "gurobi-chart-data.csv", RESULTS / "gurobi-chart-data.csv")
    for suffix in (".aux", ".log", ".nav", ".out", ".snm", ".toc", ".vrb"):
        (DECK / f"{NAME}{suffix}").unlink(missing_ok=True)
    write_infographic(groups["Huge"])
    print(f"Export: {ROOT / 'Comparison' / f'{NAME}.pdf'}")


if __name__ == "__main__":
    main()
