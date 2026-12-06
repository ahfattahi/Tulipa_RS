import argparse
import csv
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
REGISTRY = ROOT / "upstream-packages.csv"
DEFAULT_PACKAGE = "TulipaEnergyModel.jl"


def relevant(path):
    """Files of TulipaEnergyModel.jl that the model port tracks."""
    return (
        path.startswith("src/") and path.endswith((".jl", ".sql", ".json"))
    ) or (path.startswith("test/") and path.endswith(".jl")) or path.startswith(
        "test/inputs/"
    )


def everything(_path):
    return True


FILTERS = {"julia-sources": relevant, "all": everything}


def targets_of(row):
    """A Julia file may be ported to several Rust files, separated by `;`."""
    return [target for target in row["planned_rust_path"].split(";") if target]


def read_mapping(path):
    with path.open(encoding="utf-8-sig", newline="") as file:
        rows = list(csv.DictReader(file))
    commits = {row["upstream_commit"] for row in rows}
    sources = [row["upstream_path"] for row in rows]
    targets = [target for row in rows for target in targets_of(row)]
    if not rows or len(commits) != 1 or len(sources) != len(set(sources)):
        raise ValueError("mapping must contain one pinned commit and unique source paths")
    if len(targets) != len(set(targets)):
        raise ValueError("mapping contains duplicate destination paths")
    return commits.pop(), {row["upstream_path"]: row["upstream_blob"] for row in rows}


def read_registry(path=REGISTRY):
    with path.open(encoding="utf-8-sig", newline="") as file:
        return {row["package"]: row for row in csv.DictReader(file)}


def missing_targets(mapping):
    with mapping.open(encoding="utf-8-sig", newline="") as file:
        rows = list(csv.DictReader(file))
    return [target for row in rows for target in targets_of(row) if not (ROOT / target).exists()]


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args])


def tree_blobs(repo, revision, paths=("src", "test"), keep=relevant):
    commit = git(repo, "rev-parse", "--verify", f"{revision}^{{commit}}").decode().strip()
    output = git(repo, "ls-tree", "-r", "-z", commit, "--", *paths)
    result = {}
    for record in output.split(b"\0"):
        if not record:
            continue
        metadata, raw_path = record.split(b"\t", 1)
        _, kind, blob = metadata.decode().split()
        path = raw_path.decode("utf-8")
        if kind == "blob" and keep(path):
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
    parser = argparse.ArgumentParser(
        description="Compare a package's file mapping with an upstream Git revision."
    )
    parser.add_argument("upstream_checkout", type=Path)
    parser.add_argument("--revision", default="HEAD")
    parser.add_argument(
        "--package",
        default=DEFAULT_PACKAGE,
        help="package name from upstream-packages.csv (default: %(default)s)",
    )
    parser.add_argument("--mapping", type=Path, help="override the package's mapping file")
    args = parser.parse_args()
    try:
        registry = read_registry()
        if args.package not in registry:
            raise ValueError(f"unknown package {args.package!r}; known: {', '.join(registry)}")
        package = registry[args.package]
        mapping = args.mapping or ROOT / package["mapping"]
        paths = package["tracked_paths"].split(";")
        keep = FILTERS[package["filter"]]
        baseline, mapped = read_mapping(mapping)
        _, pinned = tree_blobs(args.upstream_checkout, baseline, paths, keep)
        if mapped != pinned:
            raise ValueError("mapping does not match the pinned upstream tree")
        revision, current = tree_blobs(args.upstream_checkout, args.revision, paths, keep)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f"upstream comparison failed: {error}", file=sys.stderr)
        return 2

    changes = compare(mapped, current)
    print(f"Package:  {args.package}\nBaseline: {baseline}\nCompared: {revision}")
    for status, paths in changes.items():
        for path in paths:
            print(f"{status}: {path}")
    if not any(changes.values()):
        print("No changes in the mapped upstream files.")
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(main())
