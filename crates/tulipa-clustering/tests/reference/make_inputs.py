"""Generates the small input fixtures used by generate_fixtures.jl and the Rust tests.

Source: TulipaClustering.jl 0.5.3 `test/inputs/EU/profiles.csv` (German profiles).
Run: python make_inputs.py <path to EU/profiles.csv>
"""

import csv
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "inputs")
PROFILES = ["GER_SunPV", "GER_WindOn", "GER_WindOff", "GER_demand"]
PERIOD = 24


def main(source):
    os.makedirs(OUT, exist_ok=True)
    data = {}
    with open(source, newline="") as f:
        for r in csv.DictReader(f):
            if r["profile_name"] in PROFILES and int(r["timestep"]) <= 480:
                data[(r["profile_name"], int(r["timestep"]))] = r["value"]

    # 10.5 days of 4 profiles, year 2030 (incomplete last period of 12 hours).
    with open(os.path.join(OUT, "eu_subset.csv"), "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["year", "profile_name", "timestep", "value"])
        for p in PROFILES:
            for t in range(1, 253):
                w.writerow([2030, p, t, data[(p, t)]])

    # Initial representatives for eu_subset: day 3 and day 8 as periods 1 and 2.
    with open(os.path.join(OUT, "eu_subset_initial_representatives.csv"), "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["period", "timestep", "year", "profile_name", "value"])
        for period, day in ((1, 3), (2, 8)):
            for p in PROFILES:
                for t in range(1, PERIOD + 1):
                    w.writerow([period, t, 2030, p, data[(p, (day - 1) * PERIOD + t)]])

    # Two scenarios of 10 days, 3 profiles, milestone_year 2030.
    scenarios = {"base": 0, "alt": 240}
    profiles3 = ["GER_SunPV", "GER_WindOn", "GER_demand"]
    with open(os.path.join(OUT, "eu_scenarios.csv"), "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["milestone_year", "profile_name", "scenario", "timestep", "value"])
        for s, offset in scenarios.items():
            for p in profiles3:
                for t in range(1, 241):
                    w.writerow([2030, p, s, t, data[(p, offset + t)]])

    # Forced extreme day per scenario: the day with the highest total demand.
    with open(os.path.join(OUT, "eu_scenarios_initial_representatives.csv"), "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["period", "timestep", "milestone_year", "profile_name", "scenario", "value"])
        for s, offset in scenarios.items():
            best_day = max(
                range(1, 11),
                key=lambda d: sum(
                    float(data[("GER_demand", offset + (d - 1) * PERIOD + t)])
                    for t in range(1, PERIOD + 1)
                ),
            )
            for t in range(1, PERIOD + 1):
                for p in profiles3:
                    w.writerow([1, t, 2030, p, s, data[(p, offset + (best_day - 1) * PERIOD + t)]])


if __name__ == "__main__":
    main(sys.argv[1])
