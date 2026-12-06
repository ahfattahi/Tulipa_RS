"""Derive benchmark cases from upstream TulipaEnergyModel.jl's EU dataset.

Usage:
    python make_cases.py <EU folder> <output folder> [--rep-periods K] [--copies N]
                         [--rep-day-factor F]

--rep-periods K keeps representative periods 1..K. Periods mapped to a removed
representative period are remapped to ((rep_period - 1) mod K) + 1, so every
period keeps its total mapping weight.

--copies N replicates the whole energy system N times. Copy 1 keeps the original
asset names; copy k > 1 appends "_c<k>" to every asset name. Profiles are shared
between copies. The copies are independent networks, so the model size grows
linearly with N.

--rep-day-factor F multiplies the number of representative periods (days) by F
without copying the energy system. With N source periods, variant j = 1..F-1 of
representative period r becomes period r + j*N. Its profiles are the hourly
average of period r and a donor period ((r - 1 + 37*j) mod N) + 1, so the new
days are distinct but realistic. Each mapping weight is split equally between
r and its variants, so every period keeps its total mapping weight.

--select-rep-periods K reduces the representative periods to K real days chosen
by weighted k-medoids on the hourly profiles (squared Euclidean distance). Every
removed day is mapped to its closest kept day and the mapping weights are summed,
so the year keeps its total weight while the kept days stay representative.
"""

import argparse
import csv
from collections import OrderedDict
from pathlib import Path

ASSET_COLUMNS = ("asset", "from_asset", "to_asset")


def read(path):
    with open(path, newline="", encoding="utf-8") as file:
        reader = csv.DictReader(file)
        return reader.fieldnames, list(reader)


def write(path, fields, rows):
    with open(path, "w", newline="", encoding="utf-8") as file:
        writer = csv.DictWriter(file, fieldnames=fields, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def remap_rep_periods(name, fields, rows, keep):
    if "rep_period" not in fields:
        return rows
    if name == "rep-periods-mapping.csv":
        weights = OrderedDict()
        for row in rows:
            rep_period = (int(row["rep_period"]) - 1) % keep + 1
            key = (row["milestone_year"], row["period"], str(rep_period), row["scenario"])
            weights[key] = weights.get(key, 0.0) + float(row["weight"])
        return [
            {"milestone_year": y, "period": p, "rep_period": r, "weight": repr(w), "scenario": s}
            for (y, p, r, s), w in weights.items()
        ]
    return [row for row in rows if int(row["rep_period"]) <= keep]


DONOR_STRIDE = 37


def multiply_rep_days(tables, factor):
    rep_periods = sorted({int(row["rep_period"]) for row in tables["rep-periods-data.csv"][1]})
    count = len(rep_periods)
    if rep_periods != list(range(1, count + 1)):
        raise ValueError("representative periods must be numbered 1..N")
    donor = lambda rep, j: (rep - 1 + DONOR_STRIDE * j) % count + 1
    for name, (fields, rows) in tables.items():
        if "rep_period" not in fields:
            continue
        if name == "rep-periods-mapping.csv":
            result = []
            for row in rows:
                for j in range(factor):
                    copy = dict(row)
                    copy["rep_period"] = str(int(row["rep_period"]) + j * count)
                    copy["weight"] = repr(float(row["weight"]) / factor)
                    result.append(copy)
        elif name == "profiles-rep-periods.csv":
            values = {(row["profile_name"], row["milestone_year"], int(row["rep_period"]), row["timestep"]):
                      float(row["value"]) for row in rows}
            result = list(rows)
            for j in range(1, factor):
                for row in rows:
                    rep = int(row["rep_period"])
                    key = (row["profile_name"], row["milestone_year"], donor(rep, j), row["timestep"])
                    copy = dict(row)
                    copy["rep_period"] = str(rep + j * count)
                    copy["value"] = repr((float(row["value"]) + values.get(key, float(row["value"]))) / 2)
                    result.append(copy)
        else:
            result = list(rows)
            for j in range(1, factor):
                for row in rows:
                    copy = dict(row)
                    copy["rep_period"] = str(int(row["rep_period"]) + j * count)
                    result.append(copy)
        tables[name] = (fields, result)


def select_medoids(features, weights, k):
    """Deterministic weighted PAM: greedy build, then best-improvement swaps."""
    count = len(features)
    distance = [[sum((a - b) ** 2 for a, b in zip(features[i], features[j])) for j in range(count)]
                for i in range(count)]
    cost = lambda medoids: sum(weights[i] * min(distance[i][m] for m in medoids) for i in range(count))
    medoids = []
    while len(medoids) < k:
        medoids.append(min((c for c in range(count) if c not in medoids), key=lambda c: cost(medoids + [c])))
    current = cost(medoids)
    while True:
        best = None
        for position in range(k):
            for candidate in range(count):
                if candidate in medoids:
                    continue
                trial = medoids[:position] + [candidate] + medoids[position + 1:]
                value = cost(trial)
                if value < current - 1e-12 and (best is None or value < best[0]):
                    best = (value, trial)
        if best is None:
            break
        current, medoids = best
    medoids.sort()
    assignment = [min(medoids, key=lambda m: (distance[i][m], m)) for i in range(count)]
    return medoids, assignment


def select_rep_periods(tables, k):
    rep_periods = sorted({int(row["rep_period"]) for row in tables["rep-periods-data.csv"][1]})
    count = len(rep_periods)
    if rep_periods != list(range(1, count + 1)) or not 1 <= k <= count:
        raise ValueError("representative periods must be numbered 1..N and 1 <= K <= N")
    weights = [0.0] * count
    for row in tables["rep-periods-mapping.csv"][1]:
        weights[int(row["rep_period"]) - 1] += float(row["weight"])
    series = {}
    for row in tables["profiles-rep-periods.csv"][1]:
        key = (row["profile_name"], row["milestone_year"], int(row["timestep"]))
        series.setdefault(key, [0.0] * count)[int(row["rep_period"]) - 1] = float(row["value"])
    keys = sorted(series)
    features = [[series[key][rep] for key in keys] for rep in range(count)]
    medoids, assignment = select_medoids(features, weights, k)
    renumber = {medoid + 1: index + 1 for index, medoid in enumerate(medoids)}
    for name, (fields, rows) in tables.items():
        if "rep_period" not in fields:
            continue
        if name == "rep-periods-mapping.csv":
            merged = OrderedDict()
            for row in rows:
                rep = renumber[assignment[int(row["rep_period"]) - 1] + 1]
                key = (row["milestone_year"], row["period"], str(rep), row["scenario"])
                merged[key] = merged.get(key, 0.0) + float(row["weight"])
            result = [{"milestone_year": y, "period": p, "rep_period": r, "weight": repr(w), "scenario": s}
                      for (y, p, r, s), w in merged.items()]
        else:
            result = []
            for row in rows:
                if int(row["rep_period"]) in renumber:
                    copy = dict(row)
                    copy["rep_period"] = str(renumber[int(row["rep_period"])])
                    result.append(copy)
        tables[name] = (fields, result)
    return [medoid + 1 for medoid in medoids]


def replicate(fields, rows, copies):
    columns = [column for column in ASSET_COLUMNS if column in fields]
    if not columns:
        return rows
    result = list(rows)
    for copy in range(2, copies + 1):
        for row in rows:
            duplicate = dict(row)
            for column in columns:
                duplicate[column] = f"{row[column]}_c{copy}"
            result.append(duplicate)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("source", type=Path)
    parser.add_argument("target", type=Path)
    parser.add_argument("--rep-periods", type=int)
    parser.add_argument("--copies", type=int, default=1)
    parser.add_argument("--rep-day-factor", type=int, default=1)
    parser.add_argument("--select-rep-periods", type=int)
    args = parser.parse_args()
    if (args.copies < 1 or args.rep_day_factor < 1
            or (args.rep_periods is not None and args.rep_periods < 1)):
        parser.error("--copies, --rep-periods and --rep-day-factor must be positive")
    args.target.mkdir(parents=True, exist_ok=True)
    tables = {}
    for path in sorted(args.source.glob("*.csv")):
        fields, rows = read(path)
        if args.rep_periods is not None:
            rows = remap_rep_periods(path.name, fields, rows, args.rep_periods)
        tables[path.name] = (fields, replicate(fields, rows, args.copies))
    if args.select_rep_periods is not None:
        kept = select_rep_periods(tables, args.select_rep_periods)
        print("Kept representative periods:", " ".join(map(str, kept)))
    if args.rep_day_factor > 1:
        multiply_rep_days(tables, args.rep_day_factor)
    for name, (fields, rows) in tables.items():
        write(args.target / name, fields, rows)


if __name__ == "__main__":
    main()
