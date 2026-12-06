import csv
import tempfile
import unittest
from pathlib import Path

from tools.check_upstream import ROOT, compare, missing_targets, read_mapping, read_registry, relevant


class UpstreamMappingTests(unittest.TestCase):
    def test_detects_additions_deletions_and_changed_blobs(self):
        baseline = {"src/a.jl": "a", "src/b.jl": "b", "src/c.sql": "c"}
        current = {"src/a.jl": "a", "src/b.jl": "new", "test/test-a.jl": "d"}
        self.assertEqual(
            compare(baseline, current),
            {
                "added": ["test/test-a.jl"],
                "deleted": ["src/c.sql"],
                "changed": ["src/b.jl"],
            },
        )

    def test_only_tracks_mapped_source_categories(self):
        self.assertTrue(relevant("src/constraints/storage.jl"))
        self.assertTrue(relevant("src/input-schemas.json"))
        self.assertTrue(relevant("test/test-model.jl"))
        self.assertTrue(relevant("test/inputs/Tiny/asset.csv"))
        self.assertFalse(relevant("test/io-outputs/asset.csv"))
        self.assertFalse(relevant("docs/model.md"))

    def test_split_targets_must_not_overlap(self):
        header = ["upstream_commit", "upstream_path", "upstream_blob", "planned_rust_path", "status"]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "map.csv"

            def write(rows):
                with path.open("w", newline="", encoding="utf-8") as file:
                    csv.writer(file).writerows([header, *rows])

            write([["c", "src/a.jl", "1", "a.rs;b.rs", "implemented"], ["c", "src/b.jl", "2", "", "not_ported"]])
            self.assertEqual(read_mapping(path), ("c", {"src/a.jl": "1", "src/b.jl": "2"}))
            write([["c", "src/a.jl", "1", "a.rs;b.rs", "implemented"], ["c", "src/b.jl", "2", "b.rs", "implemented"]])
            with self.assertRaises(ValueError):
                read_mapping(path)

    def test_every_registered_mapping_points_to_existing_rust_files(self):
        registry = read_registry()
        self.assertIn("TulipaEnergyModel.jl", registry)
        self.assertIn("TulipaClustering.jl", registry)
        for package in registry.values():
            mapping = ROOT / package["mapping"]
            read_mapping(mapping)
            self.assertEqual(missing_targets(mapping), [], package["package"])


if __name__ == "__main__":
    unittest.main()
