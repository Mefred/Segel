"""Summarize checkpointed model trials, retaining failures in the denominators."""

import argparse
from collections import defaultdict
import json
from pathlib import Path
import random
import statistics


def costs(row):
    usage = [step.get("tokens", {}) for attempt in row["attempts"]
             for step in attempt["generation"].get("usage", ())]
    complete = all(attempt["generation"].get("usage") for attempt in row["attempts"])
    values = {key: sum(tokens.get(key) or 0 for tokens in usage)
              for key in ("input", "output", "reasoning")}
    values["reasoning_complete"] = (complete and not row.get("interrupted_ms")
                                    and all(tokens.get("reasoning") is not None for tokens in usage))
    return {**values, "wall_ms": row["wall_ms"], "completed": int(row["solved"]),
            "attempts": len(row["attempts"])}


def percent(delta, baseline):
    return 100 * delta / baseline if baseline else None


def compare(results, baseline, lane, metric):
    pairs = defaultdict(dict)
    for row in results:
        if row["lane"] in (baseline, lane):
            pairs[row["task"], row["repetition"]][row["lane"]] = costs(row)
    tasks = defaultdict(list)
    for (task, _), lanes in pairs.items():
        if lanes.keys() == {baseline, lane}:
            tasks[task].append((lanes[baseline], lanes[lane]))
    paired = [pair for group in tasks.values() for pair in group]
    if not paired:
        return {"paired": 0}
    before = sum(a[metric] for a, _ in paired)
    after = sum(b[metric] for _, b in paired)
    answer = {"paired": len(paired), "task_clusters": len(tasks),
              "baseline_validated": sum(a["completed"] for a, _ in paired),
              "candidate_validated": sum(b["completed"] for _, b in paired),
              "baseline": before, "candidate": after, "reduction_pct": percent(before - after, before)}
    if metric == "reasoning":
        answer["coverage_complete"] = all(a["reasoning_complete"] and b["reasoning_complete"] for a, b in paired)
        if not answer["coverage_complete"]:
            answer["reduction_pct"] = None
            return answer
    if len(tasks) > 1 and before:
        rng = random.Random(20251225)
        totals = [(sum(a[metric] for a, _ in group), sum(b[metric] for _, b in group))
                  for group in tasks.values()]
        draws = []
        for _ in range(4000):
            sample = rng.choices(totals, k=len(totals))
            a, b = (sum(column) for column in zip(*sample))
            if a:
                draws.append(percent(a - b, a))
        draws.sort()
        answer["cluster_bootstrap_95_pct"] = [draws[len(draws) * 25 // 1000],
                                               draws[len(draws) * 975 // 1000]]
    return answer


def replay_summary(report):
    totals = {}
    for lane in report["metadata"]["lanes"]:
        rows = [block["lanes"][lane] for block in report["results"]]
        local = [sum(stage["wall_ns"] for stage in row["stages"]) for row in rows]
        total = [work + row["native_holdout_ns"] for work, row in zip(local, rows)]
        totals[lane] = total
        print(f"{lane}: {len(rows)} correct holdouts, median {statistics.median(local) / 1e6:.3f} ms "
              f"for edit and feedback, {statistics.median(total) / 1e6:.2f} ms through native holdout")
    rust, segel = totals["rust-incremental"], totals["segel-session"]
    deltas = [(a - b) / 1e6 for a, b in zip(rust, segel)]
    print(f"Segel faster in {sum(delta > 0 for delta in deltas)}/{len(deltas)} pairs. "
          f"Paired median saving {statistics.median(deltas):.2f} ms "
          f"(range {min(deltas):.2f}–{max(deltas):.2f} ms).")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path)
    args = parser.parse_args()
    report = json.loads(args.report.read_text())
    if report["results"] and "lanes" in report["results"][0]:
        replay_summary(report)
        return
    metadata = report["metadata"]
    interruptions = defaultdict(float)
    for row in report.get("interruptions", ()):
        interruptions[row["task"], row["repetition"], row["lane"]] += row["wall_ms"]
    results = []
    for row in report["results"]:
        extra = interruptions.pop((row["task"], row["repetition"], row["lane"]), 0.0)
        results.append({**row, "interrupted_ms": extra, "wall_ms": row["wall_ms"] + extra})
    planned = len(metadata["tasks"]) * metadata["repeats"]
    for lane in metadata["lanes"]:
        measured = [costs(row) for row in results if row["lane"] == lane]
        total_ms = sum(row["wall_ms"] for row in measured)
        successes = sum(row["completed"] for row in measured)
        per_validated = f"{total_ms / successes / 1000:.2f}" if successes else "unavailable"
        print(f"{lane}: {successes}/{len(measured)} validated ({planned} planned); "
              f"{total_ms / 1000:.2f} s total; "
              f"{per_validated} s per validated task; "
              f"{sum(row['attempts'] for row in measured)} attempts; "
              f"reported tokens {sum(row['input'] for row in measured)} input, "
              f"{sum(row['output'] for row in measured)} output, "
              f"{sum(row['reasoning'] for row in measured)} reasoning")
    if "rust-source" in metadata["lanes"]:
        for lane in metadata["lanes"]:
            if lane != "rust-source":
                for metric in ("wall_ms", "reasoning"):
                    print(lane, metric, json.dumps(compare(results, "rust-source", lane, metric)))
    print(f"Setup {report.get('setup_ms', 0):.1f} ms; interruptions {len(report.get('interruptions', []))}. "
          f"Stopped: {report.get('stopped', 'none recorded')}.")
    if interruptions:
        print(f"Incomplete interrupted trials consumed {sum(interruptions.values()) / 1000:.2f} s "
              "outside the completed-pair totals.")


if __name__ == "__main__":
    main()
