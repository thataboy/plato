#!/usr/bin/env python3
"""Compare warm rounds from two epub-layout-profile TSV files."""
import csv
import statistics
import sys


def read(path):
    with open(path, newline="") as stream:
        rows = list(csv.DictReader(stream, delimiter="\t"))
    return {(row["case"], int(row["round"])): row for row in rows if int(row["round"]) > 0}


cached, uncached = map(read, sys.argv[1:3])
if cached.keys() != uncached.keys():
    raise SystemExit("case/round sets differ")
for key in cached:
    if cached[key]["plan_calls"] != uncached[key]["plan_calls"]:
        raise SystemExit(f"font plan call counts differ for {key}")

print("case\tcached_ms\tuncached_ms\tspeedup\tcached_shape_calls\tuncached_shape_calls")
for case in sorted({case for case, _ in cached}):
    keys = [key for key in cached if key[0] == case]
    c = statistics.median(float(cached[key]["total_ms"]) for key in keys)
    u = statistics.median(float(uncached[key]["total_ms"]) for key in keys)
    c_shape = statistics.median(int(cached[key]["shape_calls"]) for key in keys)
    u_shape = statistics.median(int(uncached[key]["shape_calls"]) for key in keys)
    print(f"{case}\t{c:.3f}\t{u:.3f}\t{u/c:.2f}x\t{c_shape:.0f}\t{u_shape:.0f}")
