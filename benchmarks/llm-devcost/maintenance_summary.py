"""Summarize checkpointed model trials, retaining failures in the denominators."""

import argparse
from collections import defaultdict
import json
from pathlib import Path
import random
import statistics


def process_samples(value):
    if isinstance(value, dict):
        if {"cpu_seconds", "max_rss_kib"} <= value.keys():
            yield value
        else:
            for child in value.values():
                yield from process_samples(child)
    elif isinstance(value, list):
        for child in value:
            yield from process_samples(child)


def costs(row):
    attempts = row.get("attempts") or [row]
    generations = [attempt["generation"] for attempt in attempts]
    steps = [step for generation in generations for step in generation.get("usage", ())]
    usage = [step.get("tokens", {}) for step in steps]
    complete = all(generation.get("usage") for generation in generations) and not row.get("interrupted_ms")
    values = {key: sum(tokens.get(key) or 0 for tokens in usage)
              for key in ("input", "output", "reasoning")}
    values["reasoning_complete"] = complete and all(tokens.get("reasoning") is not None for tokens in usage)
    for key in ("read", "write"):
        values[f"cache_{key}"] = sum((tokens.get("cache") or {}).get(key) or 0 for tokens in usage)
    tools = [event for event in row.get("tools", ()) if "tool" in event]
    tool_ms = sum(event["wall_ns"] for event in tools) / 1e6
    generation_ms = sum(generation["wall_ms"] for generation in generations)
    local_ms = max(0, row["wall_ms"] - generation_ms) + tool_ms
    dollars = [step["cost"] for step in steps if isinstance(step.get("cost"), (int, float))]
    subprocesses = list(process_samples(tools))
    for attempt in attempts:
        subprocesses.extend(process_samples({key: attempt[key] for key in
            ("development_native", "held_out") if key in attempt}))
    context_bytes = (row.get("context") or {}).get("output_bytes", 0)
    context_bytes += sum(event["reply_bytes"] for event in tools if event["tool"] == "context")
    values.update(provider_failures=sum(not generation["ok"] for generation in generations),
                  model_requests=sum(len(generation.get("transmissions") or [generation])
                                     for generation in generations),
                  tool_calls=len(tools), initial_prompt_bytes=len(attempts[0]["prompt"].encode()),
                  context_reply_bytes=context_bytes, tool_edits=sum(event["tool"] == "edit" for event in tools),
                  subprocess_cpu=sum(item["cpu_seconds"] for item in subprocesses),
                  subprocess_rss=max((item["max_rss_kib"] for item in subprocesses), default=None),
                  hosted_ms=max(0, generation_ms - tool_ms), local_ms=local_ms,
                  observed_dollars=sum(dollars) if dollars else None,
                  usage_complete=int(complete))
    return {**values, "wall_ms": row["wall_ms"], "completed": int(row["solved"]),
            "attempts": len(attempts)}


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


def lane_summary(rows, lanes):
    for lane in lanes:
        measured = [costs(row) for row in rows if row["lane"] == lane]
        total_ms = sum(row["wall_ms"] for row in measured)
        successes = sum(row["completed"] for row in measured)
        per_validated = f"{total_ms / successes / 1000:.2f} s" if successes else "unavailable"
        costs_available = [row["observed_dollars"] for row in measured if row["observed_dollars"] is not None]
        dollars = f"${sum(costs_available):.6f} observed" if costs_available else "cost unavailable"
        print(f"{lane}: {successes}/{len(measured)} validated; {total_ms / 1000:.2f} s total; "
              f"{per_validated} per validated task; {dollars}")
        print(f"  {sum(row['hosted_ms'] for row in measured) / 1000:.3f} s hosted/CLI, "
              f"{sum(row['local_ms'] for row in measured) / 1000:.3f} s local/tool; "
              f"{sum(row['model_requests'] for row in measured)} requests, "
              f"{sum(row['tool_calls'] for row in measured)} tools "
              f"({sum(row['tool_edits'] for row in measured)} edit calls), "
              f"{sum(row['provider_failures'] for row in measured)} infrastructure failures")
        print(f"  {sum(row['initial_prompt_bytes'] for row in measured)} initial prompt bytes; "
              f"{sum(row['context_reply_bytes'] for row in measured)} context reply bytes; "
              f"reported input {sum(row['input'] for row in measured)}, "
              f"cache read/write {sum(row['cache_read'] for row in measured)}/{sum(row['cache_write'] for row in measured)}, "
              f"output {sum(row['output'] for row in measured)}, "
              f"reasoning {sum(row['reasoning'] for row in measured)}; "
              f"usage observed for every attempt in {sum(row['usage_complete'] for row in measured)}/{len(measured)} trials")
        rss = [row["subprocess_rss"] for row in measured if row["subprocess_rss"] is not None]
        if rss:
            print(f"  Measured subprocesses: {sum(row['subprocess_cpu'] for row in measured):.3f} CPU s, "
                  f"max wait4 RSS {max(rss)} KiB (wrapper included)")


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
    lanes = metadata["lanes"]
    blocks = defaultdict(set)
    for row in results:
        blocks[row["task"], row["repetition"]].add(row["lane"])
    paired = [row for row in results if blocks[row["task"], row["repetition"]] == set(lanes)]
    complete_blocks = len(paired) // len(lanes)
    print(f"{report.get('category', 'controlled')}. "
          f"{complete_blocks}/{planned} balanced blocks, {len(results)} recorded trials.")
    lane_summary(paired, lanes)
    if len(paired) != len(results):
        print("All recorded trials, including incomplete blocks:")
        lane_summary(results, lanes)
    baseline = "rust-source" if "rust-source" in lanes else "rust-tools"
    if baseline in lanes:
        for lane in lanes:
            if lane != baseline:
                for metric in ("wall_ms", "reasoning"):
                    print(lane, metric, json.dumps(compare(paired, baseline, lane, metric)))
    print(f"Setup {report.get('setup_ms', 0):.1f} ms; interruptions {len(report.get('interruptions', []))}. "
          f"Stopped: {report.get('stopped', 'none recorded')}.")
    if interruptions:
        print(f"Incomplete interrupted trials consumed {sum(interruptions.values()) / 1000:.2f} s "
              "outside the completed-pair totals.")


if __name__ == "__main__":
    main()
