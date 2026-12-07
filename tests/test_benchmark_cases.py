import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

script = Path(__file__).resolve().parents[1] / "Comparison" / "scripts" / "run_benchmarks.py"
spec = importlib.util.spec_from_file_location("run_benchmarks", script)
benchmark = importlib.util.module_from_spec(spec)
spec.loader.exec_module(benchmark)
slide_spec = importlib.util.spec_from_file_location("build_slides", script.with_name("build_slides.py"))
slides = importlib.util.module_from_spec(slide_spec)
slide_spec.loader.exec_module(slides)
cases_spec = importlib.util.spec_from_file_location("make_cases", script.with_name("make_cases.py"))
make_cases = importlib.util.module_from_spec(cases_spec)
cases_spec.loader.exec_module(make_cases)


class BenchmarkCaseTests(unittest.TestCase):
    def sample(self, variables=12_943_640, constraints=13_905_160):
        return dict(case="EU-huge-x8", variables=variables,
                    integer_variables=0, constraints=constraints, nonzeros=31_911_440)

    def test_huge_case_requires_both_size_thresholds(self):
        benchmark.validate_case([self.sample()], "EU-huge-x8")
        for sample in [self.sample(variables=11_999_999),
                       self.sample(constraints=11_999_999)]:
            with self.subTest(sample=sample), self.assertRaisesRegex(RuntimeError, "size threshold"):
                benchmark.validate_case([sample], "EU-huge-x8")

    def test_rejects_mismatched_counts_across_implementations(self):
        with self.assertRaisesRegex(RuntimeError, "differing model counts"):
            benchmark.validate_case([self.sample(), self.sample(constraints=13_905_161)],
                                    "EU-huge-x8")

    def test_rejects_missing_case_samples(self):
        with self.assertRaisesRegex(RuntimeError, "Missing"):
            benchmark.validate_case([], "EU-huge-x8")


class GurobiBenchmarkTests(unittest.TestCase):
    def record(self, objective):
        return dict(case="EU-small-30rp", variables=1, integer_variables=0, constraints=1,
                    nonzeros=1, gurobi_solve={"objective": objective})

    def test_rejects_differing_gurobi_objectives(self):
        benchmark.validate_case([self.record(100.0), self.record(100.005)],
                                "EU-small-30rp", gurobi=True)
        with self.assertRaisesRegex(RuntimeError, "objectives differ"):
            benchmark.validate_case([self.record(100.0), self.record(100.1)],
                                    "EU-small-30rp", gurobi=True)

    def test_julia_solve_stages_move_jit_and_sum_to_wall_time(self):
        result = {
            "script_started_unix": 0.0, "repeat": 1, "duckdb_version": "v1.4.4",
            "duckdb_threads": 1, "using_seconds": 4.0, "using_compile_seconds": 1.0,
            "load_seconds": [2.0],
            "phase_seconds": [{"jit/load": 0.5, "gurobi_environment": 0.3,
                               "jit/gurobi_environment": 0.1, "model_assembly": 3.0,
                               "jit/model_assembly": 1.0}],
            "gurobi_solve": {"status": "OPTIMAL", "environment_seconds": 0.3,
                             "load_seconds": 2.0, "load_compile_seconds": 0.2,
                             "optimize_seconds": 5.0, "optimize_compile_seconds": 0.1,
                             "save_solution_seconds": 4.0, "save_solution_compile_seconds": 3.0,
                             "export_seconds": 1.0, "export_compile_seconds": 0.0},
            "total_compile_seconds": 9.0,
        }
        completed = type("Completed", (), dict(returncode=0, stderr="",
                                               stdout="Set parameter\n" + json.dumps(result)))
        with tempfile.TemporaryDirectory() as folder, \
                patch.object(benchmark.subprocess, "run", return_value=completed), \
                patch.object(benchmark.time, "time", return_value=0.0), \
                patch.object(benchmark.time, "perf_counter", side_effect=[0.0, 30.0]):
            record = benchmark.run(["julia"], "julia", "EU-small-30rp", 1, Path(folder), {},
                                   gurobi=True)
        stages = record["stages"]
        # 5.9 s is compiled inside named stages; the other 3.1 s, outside them, also counts as JIT.
        self.assertAlmostEqual(stages["jit_compilation"], 9.0)
        self.assertAlmostEqual(stages["gurobi_environment"], 0.2)
        self.assertAlmostEqual(stages["gurobi_load"], 1.8)
        self.assertAlmostEqual(stages["solver"], 4.9)
        self.assertAlmostEqual(stages["solution_retrieval_and_save"], 1.0)
        self.assertAlmostEqual(sum(stages.values()), 30.0, places=9)

    def test_rejects_non_optimal_gurobi_result(self):
        result = {"script_started_unix": 0.0, "repeat": 1, "duckdb_version": "v1.4.4",
                  "duckdb_threads": 1, "build_threads": 8, "load_seconds": [1.0],
                  "phase_seconds": [{}], "gurobi_solve": {"status": "TimeLimit"}}
        completed = type("Completed", (), dict(returncode=0, stderr="", stdout=json.dumps(result)))
        with tempfile.TemporaryDirectory() as folder, \
                patch.object(benchmark.subprocess, "run", return_value=completed), \
                self.assertRaisesRegex(RuntimeError, "optimal"):
            benchmark.run(["rust"], "rust-parallel", "EU-small-15x2rd", 1, Path(folder), {}, gurobi=True)


class RepDayFactorTests(unittest.TestCase):
    def test_new_days_split_weights_and_blend_profiles(self):
        tables = {
            "rep-periods-data.csv": (["milestone_year", "rep_period"],
                                     [{"milestone_year": "2050", "rep_period": str(r)} for r in (1, 2)]),
            "rep-periods-mapping.csv": (["period", "rep_period", "weight"],
                                        [{"period": "1", "rep_period": "1", "weight": "0.6"},
                                         {"period": "1", "rep_period": "2", "weight": "0.4"}]),
            "profiles-rep-periods.csv": (
                ["profile_name", "milestone_year", "rep_period", "timestep", "value"],
                [{"profile_name": "wind", "milestone_year": "2050", "rep_period": str(r),
                  "timestep": "1", "value": value} for r, value in ((1, "0.2"), (2, "0.6"))]),
            "asset.csv": (["asset"], [{"asset": "a"}]),
        }
        make_cases.multiply_rep_days(tables, 3)
        self.assertEqual([row["rep_period"] for row in tables["rep-periods-data.csv"][1]],
                         ["1", "2", "3", "4", "5", "6"])
        mapping = tables["rep-periods-mapping.csv"][1]
        self.assertEqual(len(mapping), 6)
        self.assertAlmostEqual(sum(float(row["weight"]) for row in mapping), 1.0)
        values = {row["rep_period"]: float(row["value"]) for row in tables["profiles-rep-periods.csv"][1]}
        # Day 3 is day 1 blended with its donor day 2 (stride 37 wraps over two days).
        self.assertAlmostEqual(values["3"], 0.4)
        self.assertAlmostEqual(values["4"], 0.4)
        self.assertEqual(tables["asset.csv"][1], [{"asset": "a"}])

    def test_medoid_selection_keeps_closest_days_and_total_weight(self):
        days = {1: "0.10", 2: "0.12", 3: "0.90", 4: "0.88"}
        tables = {
            "rep-periods-data.csv": (["milestone_year", "rep_period"],
                                     [{"milestone_year": "2050", "rep_period": str(r)} for r in days]),
            "rep-periods-mapping.csv": (
                ["milestone_year", "period", "rep_period", "weight", "scenario"],
                [{"milestone_year": "2050", "period": str(r), "rep_period": str(r), "weight": w,
                  "scenario": "1"} for r, w in ((1, "1"), (2, "3"), (3, "2"), (4, "1"))]),
            "profiles-rep-periods.csv": (
                ["profile_name", "milestone_year", "rep_period", "timestep", "value"],
                [{"profile_name": "wind", "milestone_year": "2050", "rep_period": str(r),
                  "timestep": "1", "value": v} for r, v in days.items()]),
        }
        self.assertEqual(make_cases.select_rep_periods(tables, 2), [2, 3])
        weights = {}
        for row in tables["rep-periods-mapping.csv"][1]:
            weights[row["rep_period"]] = weights.get(row["rep_period"], 0.0) + float(row["weight"])
        self.assertEqual(weights, {"1": 4.0, "2": 3.0})
        values = [row["value"] for row in tables["profiles-rep-periods.csv"][1]]
        self.assertEqual(values, ["0.12", "0.90"])


class SlideDataTests(unittest.TestCase):
    def test_multiyear_cases_build_identical_models_without_solving(self):
        sizes = []
        for label, case, rep_days, _, folder in slides.CASES:
            self.assertLessEqual(rep_days, 365)
            group = slides.read_case(folder, case)
            self.assertEqual(set(group["implementations"]), {"julia", "rust-parallel"})
            for data in group["implementations"].values():
                self.assertAlmostEqual(sum(data["stages"].values()), data["wall"], delta=1e-6 * data["wall"])
            self.assertGreater(group["implementations"]["julia"]["stages"]["JIT"], 0)
            sizes.append(group["counts"][0])
        self.assertEqual(sizes, sorted(sizes))

    def test_gurobi_cases_are_optimal_and_match(self):
        for label, case, _, folder, _ in slides.CASES:
            with self.subTest(case=case):
                gurobi = slides.read_case(folder, case, gurobi=True)
                self.assertLess(gurobi["objective_spread"], 1e-4)
                self.assertGreater(gurobi["implementations"]["julia"]["stages"]["Gurobi solve"], 0)

    def test_incomplete_stage_grouping_is_rejected(self):
        label, case, _, _, folder = slides.CASES[0]
        with patch.object(slides, "ALL_STAGES", slides.ALL_STAGES - {"load"}):
            with self.assertRaisesRegex(RuntimeError, "every measured stage"):
                slides.read_case(folder, case)


if __name__ == "__main__":
    unittest.main()
