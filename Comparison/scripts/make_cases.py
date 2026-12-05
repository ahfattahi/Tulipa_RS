"""Derive benchmark cases from upstream TulipaEnergyModel.jl's EU dataset.

Usage:
    python make_cases.py <EU folder> <output folder> [--rep-periods K] [--copies N]

--rep-periods K keeps representative periods 1..K. Periods mapped to a removed
representative period are remapped to ((rep_period - 1) mod K) + 1, so every
period keeps its total mapping weight.

--copies N replicates the whole energy system N times. Copy 1 keeps the original
asset names; copy k > 1 appends "_c<k>" to every asset name. Profiles are shared
between copies. The copies are independent networks, so the model size grows
linearly with N.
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
    args = parser.parse_args()
    if args.copies < 1 or (args.rep_periods is not None and args.rep_periods < 1):
        parser.error("--copies and --rep-periods must be positive")
    args.target.mkdir(parents=True, exist_ok=True)
    for path in sorted(args.source.glob("*.csv")):
        fields, rows = read(path)
        if args.rep_periods is not None:
            rows = remap_rep_periods(path.name, fields, rows, args.rep_periods)
        rows = replicate(fields, rows, args.copies)
        write(args.target / path.name, fields, rows)


if __name__ == "__main__":
    main()
