"""Summarize a `benchmark --sample-stacks` profile: where the build's wall time goes.

Each sample of the main thread is assigned to
  * a step: the outermost tulipa_energy_model function on the stack below the
    compile entry points (e.g. `constraints::consumer::add_consumer_constraints`);
  * a category, from the innermost frame that is not generic library code:
      - "DuckDB engine":   DuckDB's C++ code (query execution, incl. waiting for its workers)
      - "duckdb-rs/arrow": the Rust bindings converting results to Rust values
      - "Tulipa Rust":     our own Rust code (model building, hashing, string formatting, ...)
      - "other":           anything else (allocator/system frames with no known caller)
The average number of busy cores per step comes from process CPU time deltas.

Usage: python profile_report.py <exe> <stacks file> [--llvm-bin DIR] [--top N]
"""
import argparse
import bisect
import collections
import os
import re
import subprocess

COMPILE_ENTRY = ("compile_impl", "compile_model_with_timings", "compile_model_with_metadata",
                 "compile_model")
CATEGORIES = ["DuckDB engine", "duckdb-rs/arrow", "Tulipa Rust", "other"]


def tool(llvm_bin, name):
    return os.path.join(llvm_bin, name) if llvm_bin else name


def load_symbols(exe, llvm_bin):
    nm = subprocess.run([tool(llvm_bin, "llvm-nm"), "--defined-only", exe],
                        capture_output=True, text=True, check=True).stdout
    symbols = {}
    for line in nm.splitlines():
        parts = line.split(" ", 2)
        if len(parts) == 3 and parts[1] in "Tt" and not parts[2].startswith(("$", ".")):
            symbols.setdefault(int(parts[0], 16), parts[2])
    addresses = sorted(symbols)
    mangled = [symbols[a] for a in addresses]
    demangled = subprocess.run([tool(llvm_bin, "llvm-cxxfilt")], input="\n".join(mangled),
                               capture_output=True, text=True, check=True).stdout.splitlines()
    preferred = 0x140000000
    for line in subprocess.run([tool(llvm_bin, "llvm-objdump"), "-p", exe],
                               capture_output=True, text=True, check=True).stdout.splitlines():
        if line.strip().startswith("ImageBase"):
            preferred = int(line.split()[-1], 16)
            break
    return addresses, mangled, demangled, preferred


def category(mangled, demangled):
    if mangled.startswith("_R"):
        name = demangled.lstrip("<")
        if name.startswith("tulipa_energy_model::"):
            return "Tulipa Rust"
        if name.startswith(("duckdb::", "arrow")):
            return "duckdb-rs/arrow"
        return None
    return "DuckDB engine" if "duckdb" in demangled else None


def short(demangled):
    name = re.sub(r"\.llvm\.\d+$", "", demangled).lstrip("<")
    return name.removeprefix("tulipa_energy_model::")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("exe")
    parser.add_argument("stacks")
    parser.add_argument("--llvm-bin", default="")
    parser.add_argument("--top", type=int, default=25)
    args = parser.parse_args()

    addresses, mangled, demangled, preferred = load_symbols(args.exe, args.llvm_bin)
    with open(args.stacks, encoding="utf-8") as file:
        header = file.readline().split()
        base, size = int(header[1], 16), int(header[2], 16)
        lines = file.read().splitlines()

    cache = {}

    def resolve(address):
        if address not in cache:
            if not base <= address < base + size:
                cache[address] = None
            else:
                i = bisect.bisect_right(addresses, address - base + preferred) - 1
                cache[address] = i if i >= 0 else None
        return cache[address]

    wall = collections.Counter()
    cpu = collections.Counter()
    split = collections.defaultdict(collections.Counter)
    hot = collections.defaultdict(collections.Counter)
    previous_time = previous_cpu = None
    for line in lines:
        fields = line.split()
        time_ns, cpu_100ns = int(fields[0]), int(fields[1])
        frames = [int(f, 16) - (1 if i else 0) for i, f in enumerate(fields[2:])]
        if previous_time is None:
            previous_time, previous_cpu = time_ns, cpu_100ns
            continue
        dt = (time_ns - previous_time) / 1e9
        dcpu = (cpu_100ns - previous_cpu) / 1e7
        previous_time, previous_cpu = time_ns, cpu_100ns

        symbols = [resolve(frame) for frame in frames]
        step = "[outside build]"
        in_build = False
        for index in reversed(symbols):
            if index is None or category(mangled[index], demangled[index]) != "Tulipa Rust":
                continue
            name = short(demangled[index])
            if name.split("::")[-1].split("<")[0] in COMPILE_ENTRY or "compile_impl" in name:
                in_build = True
                step = "[compile_impl itself]"
                continue
            if in_build or step == "[outside build]":
                step = name if in_build else "[outside build] " + name
                break
        kind, culprit = "other", None
        for index in symbols:
            if index is None:
                continue
            found = category(mangled[index], demangled[index])
            if found:
                kind, culprit = found, short(demangled[index])
                break
        wall[step] += dt
        cpu[step] += dcpu
        split[step][kind] += dt
        if culprit and not step.startswith("[outside"):
            hot[kind][culprit] += dt

    build_steps = [s for s in wall if not s.startswith("[outside")]
    total = sum(wall[s] for s in build_steps)
    print(f"Sampled build wall time: {total:.1f} s "
          f"({sum(wall.values()):.1f} s including load/other)\n")
    header = f"{'step':<72} {'wall s':>7} {'%build':>6} " + " ".join(
        f"{c[:15]:>15}" for c in CATEGORIES) + f" {'cores':>6}"
    print(header)
    print("-" * len(header))
    totals = collections.Counter()
    for step in sorted(wall, key=wall.get, reverse=True):
        w = wall[step]
        if w < 0.05:
            continue
        shares = " ".join(f"{100 * split[step][c] / w:>14.0f}%" for c in CATEGORIES)
        pct = 100 * w / total if step in build_steps else float("nan")
        print(f"{step[:72]:<72} {w:>7.2f} {pct:>6.1f} {shares} {cpu[step] / w:>6.1f}")
        if step in build_steps:
            totals.update(split[step])
    print("-" * len(header))
    shares = " ".join(f"{100 * totals[c] / total:>14.0f}%" for c in CATEGORIES)
    build_cpu = sum(cpu[s] for s in build_steps)
    print(f"{'TOTAL build':<72} {total:>7.2f} {100.0:>6.1f} {shares} {build_cpu / total:>6.1f}")
    for kind in ["Tulipa Rust", "duckdb-rs/arrow", "DuckDB engine"]:
        print(f"\nHottest functions attributed to {kind}:")
        for name, seconds in hot[kind].most_common(args.top):
            print(f"  {seconds:>7.2f} s  {name[:150]}")


if __name__ == "__main__":
    main()
