import importlib.util
from pathlib import Path
import unittest

script = Path(__file__).resolve().parents[1] / "Comparison" / "scripts" / "run_benchmarks.py"
spec = importlib.util.spec_from_file_location("run_benchmarks", script)
benchmark = importlib.util.module_from_spec(spec)
spec.loader.exec_module(benchmark)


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


if __name__ == "__main__":
    unittest.main()
