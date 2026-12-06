"""Build the Tulipa_RS vs TulipaEnergyModel.jl comparison deck and the README infographic.

Model building: fresh-process results of the multi-year cases (milestone years 2030,
2040 and 2050 with 10 / 30 / 100 / 365 representative days per year) from
Comparison/results/multiyear-final and multiyear-huge-final.
End to end with Gurobi: the small case in Comparison/results/gurobi-small-15x2.

Checks that both implementations build identical models, writes TikZ charts and
metrics to TNO-Slide-Template/generated, compiles rust-vs-julia-gurobi.tex with
LuaLaTeX, exports the PDF to Comparison/ and writes docs/assets/benchmark-highlights.svg
from the huge case.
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

# label, case, representative days per year, results folder
CASES = [
    ("Small", "EU-MY-10rd", 10, "multiyear-final"),
    ("Medium", "EU-MY-30rd", 30, "multiyear-final"),
    ("Large", "EU-MY-100rd", 100, "multiyear-final"),
    ("Huge", "EU-MY-365rd", 365, "multiyear-huge-final"),
]
GUROBI_CASE = ("EU-small-15x2rd", "gurobi-small-15x2")
IMPLEMENTATIONS = [
    ("julia", r"\TulipModel"),
    ("rust", r"\TulipaRS{} (1 worker)"),
    ("rust-parallel", r"\TulipaRS{} (8 workers)"),
]
# The Julia JuMP counting audit is a benchmark-only check, not part of a Tulipa run.
SOLVE_STAGES = ["gurobi_environment", "gurobi_load", "solver", "solution_retrieval_and_save", "export_solution"]
GROUPS = [
    ("Start-up, packages", "GroupStart", ["runtime_startup", "packages", "warmup"]),
    ("JIT compilation", "GroupJit", ["jit_compilation"]),
    ("Read and validate", "GroupRead", ["load", "defaults", "optional_tables_and_scenarios", "validation"]),
    ("Pre-processing", "GroupPrep", ["partitions", "merged_tables", "lowest_resolution", "highest_resolution",
                                     "variable_indices", "constraint_indices"]),
    ("Model assembly", "GroupAssembly", ["profiles_and_model_assembly"]),
    ("Other", "GroupOther", ["other_process"]),
]
GUROBI_GROUPS = GROUPS[:5] + [
    ("To Gurobi", "SolveLight", ["gurobi_environment", "gurobi_load"]),
    ("Gurobi solve", "SolveDark", ["solver"]),
    ("Save and export", "GroupSave", ["solution_retrieval_and_save", "export_solution"]),
    GROUPS[5],
]
ALL_STAGES = {stage for _, _, stages in GUROBI_GROUPS for stage in stages} | {"audit"}


def check_record(record, label):
    if record["repeat"] != 1 or record["duckdb_version"] != "v1.4.4" or record["duckdb_threads"] != 1:
        raise RuntimeError(f"Unmatched DuckDB settings or repeat count: {label}")
    if set(record["stages"]) != ALL_STAGES:
        raise RuntimeError(f"Chart grouping does not cover every measured stage: {label}")
    if any(not math.isfinite(v) or v < 0 for v in record["stages"].values()):
        raise RuntimeError(f"Invalid stage time: {label}")
    if not math.isclose(sum(record["stages"].values()), record["wall_seconds"], rel_tol=1e-9, abs_tol=1e-9):
        raise RuntimeError(f"Stage times do not add up to wall time: {label}")


def summarise(records, groups):
    median = statistics.median
    return {
        "samples": len(records),
        "run": median([r["wall_seconds"] - r["stages"]["audit"] for r in records]),
        "groups": {label: median([sum(r["stages"][s] for s in stages) for r in records])
                   for label, _, stages in groups},
        "gb": median([r["peak_memory_bytes_after_build"] / 1e9 for r in records]),
        "final_gb": median([r["peak_memory_bytes"] / 1e9 for r in records]),
        "files": [r["_file"] for r in records],
    }


def load(folder, implementation, case):
    paths = sorted((RESULTS / folder).glob(f"{implementation}-{case}-*.json"))
    records = []
    for path in paths:
        record = json.loads(path.read_text(encoding="utf-8"))
        record["_file"] = str(path.relative_to(ROOT)).replace("\\", "/")
        records.append(record)
    return records


def read_case(folder, case):
    data, counts = {}, set()
    for implementation, _ in IMPLEMENTATIONS:
        records = load(folder, implementation, case)
        if not records:
            raise RuntimeError(f"Missing results for {case}/{implementation} in {folder}")
        for record in records:
            check_record(record, f"{case}/{implementation}")
            expected = {"rust": 1, "rust-parallel": 8}.get(implementation)
            if expected and record.get("build_threads") != expected:
                raise RuntimeError(f"Wrong Rust worker count: {case}/{implementation}")
            if any(record["stages"][s] for s in SOLVE_STAGES):
                raise RuntimeError(f"Model-building run contains solver stages: {case}/{implementation}")
            counts.add((record["variables"], record["constraints"], record["nonzeros"]))
        data[implementation] = summarise(records, GROUPS)
    if len(counts) != 1:
        raise RuntimeError(f"Implementations built different models for {case}: {counts}")
    return {"counts": counts.pop(), "implementations": data}


def read_gurobi():
    case, folder = GUROBI_CASE
    data, counts, objectives = {}, set(), []
    for implementation in ("rust-parallel", "julia"):
        records = load(folder, implementation, case)
        if not records:
            raise RuntimeError(f"Missing Gurobi results for {case}/{implementation}")
        for record in records:
            check_record(record, f"{case}/{implementation}")
            solve = record["gurobi_solve"]
            if (solve["threads"] != 8 or solve["method"] != "barrier" or solve["crossover"] != 0
                    or solve["status"].lower() != "optimal"):
                raise RuntimeError(f"Unexpected Gurobi configuration: {case}/{implementation}")
            counts.add((record["variables"], record["constraints"], record["nonzeros"]))
            objectives.append(solve["objective"])
        data[implementation] = summarise(records, GUROBI_GROUPS)
    if len(counts) != 1:
        raise RuntimeError(f"Implementations built different models for {case}")
    spread = (max(objectives) - min(objectives)) / abs(min(objectives))
    if spread > 1e-4:
        raise RuntimeError(f"Gurobi objectives differ for {case}")
    return {"case": case, "counts": counts.pop(), "objective_spread": spread, "implementations": data}


def nice_axis(value):
    for step in (1, 2, 2.5, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000, 10000):
        if value / step <= 5:
            return step * (int(value / step) + 1), step
    raise ValueError(value)


def fmt_time(seconds):
    if seconds >= 120:
        return f"{seconds / 60:.1f} min"
    return f"{seconds:.1f} s" if seconds >= 10 else f"{seconds:.2f} s"


def fmt_count(value):
    return f"{value / 1e6:.2f}M" if value >= 1e6 else f"{value / 1e3:.0f}k"


def panel(title, rows, groups, width=4.0, label_x=-2.55, gap=0.42):
    """One stacked time chart: one bar per implementation, one segment per stage group."""
    longest = max(data["run"] for _, data in rows)
    minutes = longest >= 600
    scale = 60 if minutes else 1
    maximum, step = nice_axis(longest / scale * 1.18)
    top = 0.3 + gap * (len(rows) - 1)
    lines = [r"\begin{tikzpicture}[x=1cm,y=1cm]",
             rf"\node[font=\scriptsize\bfseries,anchor=south west] at ({label_x},{top + 0.32:.3f}) {{{title}}};"]
    tick = 0
    while tick <= maximum + 1e-9:
        x = tick / maximum * width
        lines += [rf"\draw[TNOink!10] ({x:.4f},-0.2) -- ({x:.4f},{top + 0.25:.3f});",
                  rf"\node[font=\tiny,text=TNOmuted,anchor=north] at ({x:.4f},-0.2) {{{tick:g}}};"]
        tick += step
    lines.append(rf"\node[font=\tiny,text=TNOmuted,anchor=north east] at ({width:.4f},-0.45) "
                 rf"{{{'minutes' if minutes else 'seconds'}}};")
    for row, (name, data) in enumerate(rows):
        y = top - row * gap
        lines.append(rf"\node[font=\tiny\bfseries,anchor=east] at (-0.08,{y:.3f}) {{{name}}};")
        offset = 0.0
        for glabel, color, _ in groups:
            segment = data["groups"][glabel] / scale / maximum * width
            if segment <= 0:
                continue
            lines.append(rf"\fill[{color}] ({offset:.4f},{y - 0.14:.3f}) rectangle ({offset + segment:.4f},{y + 0.14:.3f});")
            offset += segment
        lines.append(rf"\node[font=\tiny\bfseries,text=TNOblue,anchor=west] at ({offset + 0.06:.4f},{y:.3f}) "
                     rf"{{{fmt_time(data['run'])}}};")
    lines.append(r"\end{tikzpicture}")
    return "\n".join(lines)


def legend(groups):
    items = [rf"\mbox{{\textcolor{{{color}}}{{\rule{{2.2mm}}{{2.2mm}}}}\,{label}}}" for label, color, _ in groups]
    return r"{\scriptsize " + r"\hspace{2.5mm plus 1mm} ".join(items) + "}"


def share_chart(rows, width=5.4):
    """100% stacked bars: TulipEnergyModel.jl = 100%, split into what Tulipa_RS still needs and what it saves."""
    lines = [r"\begin{tikzpicture}[x=1cm,y=1cm]"]
    top = 0.55 * (len(rows) - 1)
    for tick in (0, 25, 50, 75, 100):
        x = tick / 100 * width
        lines += [rf"\draw[TNOink!10] ({x:.4f},-0.25) -- ({x:.4f},{top + 0.25:.3f});",
                  rf"\node[font=\tiny,text=TNOmuted,anchor=north] at ({x:.4f},-0.25) {{{tick}\%}};"]
    lines.append(rf"\node[font=\tiny,text=TNOmuted,anchor=north east] at ({width:.4f},-0.5) "
                 r"{share of \TulipModel{} (= 100\%)};")
    for index, (label, kept, kept_text, saved_text) in enumerate(rows):
        y = top - index * 0.55
        k = kept / 100 * width
        lines += [
            rf"\node[font=\scriptsize\bfseries,anchor=east] at (-0.1,{y:.3f}) {{{label}}};",
            rf"\fill[TNOblue] (0,{y - 0.17:.3f}) rectangle ({k:.4f},{y + 0.17:.3f});",
            rf"\fill[SaveGreen] ({k:.4f},{y - 0.17:.3f}) rectangle ({width:.4f},{y + 0.17:.3f});",
            rf"\node[font=\tiny\bfseries,text=white,anchor=west] at (0.05,{y:.3f}) {{{kept_text}}};",
            rf"\node[font=\tiny\bfseries,text=white,anchor=east] at ({width - 0.05:.4f},{y:.3f}) {{{saved_text}}};",
        ]
    lines.append(r"\end{tikzpicture}")
    return "\n".join(lines)


def svg_bar(x, y, width, label, value_text, color, text_color, max_width=300):
    return (f'    <text x="{x}" y="{y + 16}" font-size="15" fill="{text_color}">{label}</text>\n'
            f'    <rect x="{x + 150}" y="{y}" width="{max(width * max_width, 2):.1f}" height="22" rx="4" fill="{color}"/>\n'
            f'    <text x="{x + 150 + max_width + 12}" y="{y + 16}" font-size="15" font-weight="600" '
            f'fill="{text_color}">{value_text}</text>\n')


def write_infographic(huge):
    impls = huge["implementations"]
    jl, rs, rs8 = impls["julia"], impls["rust"], impls["rust-parallel"]
    variables, constraints, nonzeros = huge["counts"]
    speed1, speed8 = jl["run"] / rs["run"], jl["run"] / rs8["run"]
    ram_pct = 100 * (1 - rs["gb"] / jl["gb"])
    minutes = lambda s: f"{s / 60:.1f} min"
    grey, green, dark = "#64748b", "#059669", "#047857"
    title = (f"Huge multi-year benchmark: {speed8:.0f}x faster model building with 8 workers "
             f"({speed1:.0f}x on one thread), {ram_pct:.0f}% less peak RAM")
    desc = (f"EU model, milestone years 2030, 2040 and 2050 with 365 representative days per year "
            f"(1,095 in total): {variables / 1e6:.1f} million variables, {constraints / 1e6:.1f} million constraints, "
            f"{nonzeros / 1e6:.1f} million nonzeros. Fresh-process model building, from process start to a "
            f"built model, excluding solve: TulipEnergyModel.jl {minutes(jl['run'])}, Tulipa_RS "
            f"{minutes(rs['run'])} with 1 worker and {minutes(rs8['run'])} with 8 workers. Peak RAM after build: "
            f"TulipEnergyModel.jl {jl['gb']:.1f} GB, Tulipa_RS {rs['gb']:.1f} GB. One run per implementation.")
    svg = f"""<svg xmlns="http://www.w3.org/2000/svg" width="960" height="470" viewBox="0 0 960 470" role="img" aria-labelledby="title description">
  <title id="title">{title}</title>
  <desc id="description">{desc}</desc>
  <rect width="960" height="470" rx="18" fill="#f1f5f9"/>
  <g font-family="Segoe UI, Arial, sans-serif">
    <text x="32" y="42" font-size="24" font-weight="700" fill="#0f172a">Faster model building. Less RAM.</text>
    <text x="32" y="67" font-size="15" fill="#475569">EU network | 2030, 2040, 2050 | 365 representative days per year | {variables / 1e6:.1f}M variables | {constraints / 1e6:.1f}M constraints</text>

    <rect x="24" y="90" width="912" height="190" rx="14" fill="#ecfdf5" stroke="#059669" stroke-width="2"/>
    <text x="48" y="150" font-size="56" font-weight="700" fill="{dark}">{speed8:.0f}x</text>
    <text x="48" y="178" font-size="19" font-weight="700" fill="#0f172a">faster model building</text>
    <text x="48" y="202" font-size="14" fill="#475569">{speed1:.0f}x on a single thread</text>
    <text x="48" y="226" font-size="14" fill="#475569">Start-up, reading, validation</text>
    <text x="48" y="246" font-size="14" fill="#475569">and model construction; no solve</text>
{svg_bar(300, 122, 1.0, "TulipEnergyModel.jl", minutes(jl["run"]), grey, "#334155")}{svg_bar(300, 168, rs["run"] / jl["run"], "Tulipa_RS, 1 worker", minutes(rs["run"]), green, dark)}{svg_bar(300, 214, rs8["run"] / jl["run"], "Tulipa_RS, 8 workers", minutes(rs8["run"]), green, dark)}
    <rect x="24" y="296" width="912" height="110" rx="14" fill="#ffffff" stroke="#cbd5e1"/>
    <text x="48" y="360" font-size="44" font-weight="700" fill="{dark}">{ram_pct:.0f}%</text>
    <text x="160" y="345" font-size="18" font-weight="600" fill="#0f172a">less peak RAM</text>
    <text x="160" y="370" font-size="14" fill="#475569">after the build</text>
{svg_bar(300, 316, 1.0, "TulipEnergyModel.jl", f"{jl['gb']:.1f} GB", grey, "#334155")}{svg_bar(300, 360, rs["gb"] / jl["gb"], "Tulipa_RS, 1 worker", f"{rs['gb']:.1f} GB", green, dark)}
    <text x="32" y="436" font-size="14" fill="#334155">Same model in both: identical variables, constraints and nonzeros | DuckDB 1 thread | Julia 1 thread</text>
    <text x="32" y="458" font-size="13" fill="#475569">One fresh-process run per version; 2030 and 2040 reuse the 2050 EU data. Results vary by workload.</text>
  </g>
</svg>
"""
    INFOGRAPHIC.write_text(svg, encoding="utf-8")


def main():
    if not (DECK / "beamerthemeTNO.sty").exists():
        raise FileNotFoundError("Clone TNO-Slide-Template into the workspace first")
    OUTPUT.mkdir(exist_ok=True)
    groups = {}
    for label, case, rd, folder in CASES:
        groups[label] = {"case": case, "rep_days_per_year": rd, "total_rep_days": rd * len(YEARS),
                         **read_case(folder, case)}
    gurobi = read_gurobi()

    metrics, size_rows, time_share, ram_share, csv_rows = [], [], [], [], []
    for label, case, rd, _ in CASES:
        group = groups[label]
        impls = group["implementations"]
        jl, rs, rs8 = impls["julia"], impls["rust"], impls["rust-parallel"]
        variables, constraints, nonzeros = group["counts"]
        speed1, speed8 = jl["run"] / rs["run"], jl["run"] / rs8["run"]
        saved_pct = 100 * (1 - rs["run"] / jl["run"])
        ram_pct = 100 * (1 - rs["gb"] / jl["gb"])
        group.update(speedup_1_worker=speed1, speedup_8_workers=speed8, time_saved_percent=saved_pct,
                     ram_saved_percent=ram_pct)
        key = label.lower()
        metrics += [
            rf"\newcommand\{key}SpeedOne{{{speed1:.1f}}}",
            rf"\newcommand\{key}SpeedEight{{{speed8:.1f}}}",
            rf"\newcommand\{key}JlTime{{{fmt_time(jl['run'])}}}",
            rf"\newcommand\{key}RsTime{{{fmt_time(rs['run'])}}}",
            rf"\newcommand\{key}RsEightTime{{{fmt_time(rs8['run'])}}}",
            rf"\newcommand\{key}JlRam{{{jl['gb']:.1f}}}",
            rf"\newcommand\{key}RsRam{{{rs['gb']:.1f}}}",
            rf"\newcommand\{key}RamSaved{{{ram_pct:.0f}}}",
            rf"\newcommand\{key}TimeSaved{{{saved_pct:.0f}}}",
            rf"\newcommand\{key}Vars{{{fmt_count(variables)}}}",
        ]
        size_rows.append(rf"{label} & {rd} & {3 * rd:,} & {fmt_count(variables)} & {fmt_count(constraints)} & "
                         rf"{fmt_count(nonzeros)} \\")
        time_share.append((label, 100 - saved_pct, fmt_time(rs["run"]),
                           rf"{saved_pct:.0f}\% saved ({fmt_time(jl['run'] - rs['run'])})"))
        ram_share.append((label, 100 - ram_pct, f"{rs['gb']:.1f} GB",
                          rf"{ram_pct:.0f}\% saved ({jl['gb'] - rs['gb']:.1f} GB)"))
        title = rf"{label}: {rd} rep.\ days/year $\times$ 3 years = {3 * rd:,} rep.\ days"
        rows = [(name, impls[implementation]) for implementation, name in IMPLEMENTATIONS]
        (OUTPUT / f"{key}-time.tex").write_text(panel(title, rows, GROUPS) + "\n", encoding="ascii")
        for implementation, _ in IMPLEMENTATIONS:
            data = impls[implementation]
            for glabel, _, _ in GROUPS:
                csv_rows.append([case, rd, implementation, data["samples"], glabel, data["groups"][glabel], "s"])
            csv_rows.append([case, rd, implementation, data["samples"], "run_excluding_audit", data["run"], "s"])
            csv_rows.append([case, rd, implementation, data["samples"], "peak_ram_after_build", data["gb"], "GB"])

    grs, gjl = gurobi["implementations"]["rust-parallel"], gurobi["implementations"]["julia"]
    gvars, gcons, gnnz = gurobi["counts"]
    metrics += [
        rf"\newcommand\gurobiVars{{{fmt_count(gvars)}}}",
        rf"\newcommand\gurobiCons{{{fmt_count(gcons)}}}",
        rf"\newcommand\gurobiRsTime{{{fmt_time(grs['run'])}}}",
        rf"\newcommand\gurobiJlTime{{{fmt_time(gjl['run'])}}}",
        rf"\newcommand\gurobiSpeed{{{gjl['run'] / grs['run']:.1f}}}",
        rf"\newcommand\gurobiRsSolve{{{grs['groups']['Gurobi solve']:.1f}}}",
        rf"\newcommand\gurobiJlSolve{{{gjl['groups']['Gurobi solve']:.1f}}}",
        rf"\newcommand\gurobiRsRam{{{grs['final_gb']:.1f}}}",
        rf"\newcommand\gurobiJlRam{{{gjl['final_gb']:.1f}}}",
        rf"\newcommand\gurobiRamSaved{{{100 * (1 - grs['final_gb'] / gjl['final_gb']):.0f}}}",
        rf"\newcommand\gurobiSpread{{{gurobi['objective_spread']:.1e}}}",
    ]
    gurobi_rows = [(r"\TulipModel", gjl), (r"\TulipaRS{} (8 workers)", grs)]
    (OUTPUT / "gurobi-time.tex").write_text(
        panel(r"30 rep.\ days (15 typical days $\times$ 2), one year, solved with Gurobi", gurobi_rows,
              GUROBI_GROUPS, width=9.0, gap=0.5) + "\n", encoding="ascii")
    for implementation, data in gurobi["implementations"].items():
        for glabel, _, _ in GUROBI_GROUPS:
            csv_rows.append([gurobi["case"], 30, implementation, data["samples"], glabel, data["groups"][glabel], "s"])
        csv_rows.append([gurobi["case"], 30, implementation, data["samples"], "run_excluding_audit", data["run"], "s"])
        csv_rows.append([gurobi["case"], 30, implementation, data["samples"], "peak_ram_whole_run",
                         data["final_gb"], "GB"])

    (OUTPUT / "metrics.tex").write_text("\n".join(metrics) + "\n", encoding="ascii")
    (OUTPUT / "sizes.tex").write_text("\n".join(size_rows) + "\n", encoding="ascii")
    (OUTPUT / "legend.tex").write_text(legend(GROUPS) + "\n", encoding="ascii")
    (OUTPUT / "gurobi-legend.tex").write_text(legend(GUROBI_GROUPS) + "\n",
                                              encoding="ascii")
    (OUTPUT / "time-share.tex").write_text(share_chart(time_share) + "\n", encoding="ascii")
    (OUTPUT / "ram-share.tex").write_text(share_chart(ram_share) + "\n", encoding="ascii")
    (OUTPUT / "analysis.json").write_text(json.dumps({"build": groups, "gurobi": gurobi}, indent=2) + "\n",
                                          encoding="utf-8")
    with (OUTPUT / "chart-data.csv").open("w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["case", "rep_days_per_year", "implementation", "samples", "metric", "value", "unit"])
        writer.writerows(csv_rows)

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
    shutil.copyfile(OUTPUT / "chart-data.csv", RESULTS / "chart-data.csv")
    write_infographic(groups["Huge"])
    for suffix in ("aux", "log", "nav", "out", "snm", "toc"):
        (DECK / f"{NAME}.{suffix}").unlink(missing_ok=True)
    print(f"Export: {ROOT / 'Comparison' / f'{NAME}.pdf'}")


if __name__ == "__main__":
    main()
