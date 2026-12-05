import argparse
import csv
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent


def relevant(path):
    return (
        path.startswith("src/") and path.endswith((".jl", ".sql", ".json"))
    ) or (path.startswith("test/") and path.endswith(".jl")) or path.startswith(
        "test/inputs/"
    )


def read_mapping(path):
    with path.open(encoding="utf-8-sig", newline="") as file:
        rows = list(csv.DictReader(file))
    commits = {row["upstream_commit"] for row in rows}
    sources = [row["upstream_path"] for row in rows]
    targets = [row["planned_rust_path"] for row in rows]
    if not rows or len(commits) != 1 or len(sources) != len(set(sources)):
        raise ValueError("mapping must contain one pinned commit and unique source paths")
    if len(targets) != len(set(targets)):
        raise ValueError("mapping contains duplicate destination paths")
    return commits.pop(), {row["upstream_path"]: row["upstream_blob"] for row in rows}


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args])


def tree_blobs(repo, revision):
    commit = git(repo, "rev-parse", "--verify", f"{revision}^{{commit}}").decode().strip()
    output = git(repo, "ls-tree", "-r", "-z", commit, "--", "src", "test")
    result = {}
    for record in output.split(b"\0"):
        if not record:
            continue
        metadata, raw_path = record.split(b"\t", 1)
        _, kind, blob = metadata.decode().split()
        path = raw_path.decode("utf-8")
        if kind == "blob" and relevant(path):
            result[path] = blob
    return commit, result


def compare(mapped, current):
    old, new = set(mapped), set(current)
    return {
        "added": sorted(new - old),
        "deleted": sorted(old - new),
        "changed": sorted(path for path in old & new if mapped[path] != current[path]),
    }


def main():
    parser = argparse.ArgumentParser(description="Compare the file mapping with an upstream Git revision.")
    parser.add_argument("upstream_checkout", type=Path)
    parser.add_argument("--revision", default="HEAD")
    parser.add_argument("--mapping", type=Path, default=ROOT / "upstream-file-map.csv")
    args = parser.parse_args()
    try:
        baseline, mapped = read_mapping(args.mapping)
        _, pinned = tree_blobs(args.upstream_checkout, baseline)
        if mapped != pinned:
            raise ValueError("mapping does not match the pinned upstream tree")
        revision, current = tree_blobs(args.upstream_checkout, args.revision)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f"upstream comparison failed: {error}", file=sys.stderr)
        return 2

    changes = compare(mapped, current)
    print(f"Baseline: {baseline}\nCompared: {revision}")
    for status, paths in changes.items():
        for path in paths:
            print(f"{status}: {path}")
    if not any(changes.values()):
        print("No mapped source, schema, Julia test or input fixture changes.")
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(main())
