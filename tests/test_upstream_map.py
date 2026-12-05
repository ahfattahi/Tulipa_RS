import unittest

from tools.check_upstream import compare, relevant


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


if __name__ == "__main__":
    unittest.main()
