#!/usr/bin/env python3
"""Aggregate the phase timings (screenshot age / encode / first byte / model / execute / verify)
from bench JSONL logs. Usage: python bench/phases.py bench/runs/<label>-<stamp> """
import glob
import json
import statistics
import sys


def med(vals):
    vals = [v for v in vals if isinstance(v, (int, float))]
    return None if not vals else round(statistics.median(vals), 1)


def p90(vals):
    vals = sorted(v for v in vals if isinstance(v, (int, float)))
    return None if not vals else round(vals[max(0, int(len(vals) * 0.9) - 1)], 1)


def mean(vals):
    vals = [v for v in vals if isinstance(v, (int, float))]
    return None if not vals else round(statistics.mean(vals), 1)


def main(root):
    paths = sorted(glob.glob(f"{root}/*/logs/run-*.jsonl"))
    asks, answers, steps = [], [], []
    for p in paths:
        with open(p, encoding="utf-8", errors="replace") as f:
            events = [json.loads(line) for line in f if line.strip()]
        asks += [e for e in events if e.get("ev") == "ask"]
        answers += [e for e in events if e.get("ev") == "answered"]
        steps += [e for e in events if e.get("ev") == "step"]

    print(f"runs={len(paths)} asks={len(asks)} vision_asks={sum(1 for a in asks if a.get('images'))} answered={len(answers)} steps={len(steps)}")
    shot = [a.get("shot_age_ms") for a in asks if a.get("images")]
    enc = [(a.get("usage") or {}).get("encoded_ms") for a in answers]
    hdr = [(a.get("usage") or {}).get("headers_ms") for a in answers]
    first_byte = [(a.get("usage") or {}).get("first_event_ms") for a in answers]
    model = [a for a in answers if a.get("tier") != "local" and a.get("calls") != ["done"]]
    total = [a.get("ms") for a in model]
    first_call = [a.get("first_ms") for a in model]
    efforts = [(a.get("why"), a.get("effort"), a.get("effort_auto")) for a in asks if a.get("effort")]
    exec_ms = [s.get("exec_ms") for s in steps]
    verify_ms = [s.get("verify_ms") for s in steps]
    print("screenshot_age_ms   median", med(shot), "p90", p90(shot), "n", len(shot))
    print("encode_ms           median", med(enc), "mean", mean(enc), "p90", p90(enc), "n", len(enc))
    print("headers_ms          median", med(hdr), "mean", mean(hdr), "p90", p90(hdr), "n", len(hdr))
    print("first_event_ms      median", med(first_byte), "mean", mean(first_byte), "p90", p90(first_byte), "n", len(first_byte))
    print("model_total_ms      median", med(total), "mean", mean(total), "p90", p90(total), "n", len(total))
    print("first_call_ms       median", med(first_call), "mean", mean(first_call), "p90", p90(first_call), "n", len(first_call))
    print("exec_ms             median", med(exec_ms), "mean", mean(exec_ms), "n", len(exec_ms))
    print("verify_wait_ms      median", med(verify_ms), "mean", mean(verify_ms), "n", len(verify_ms))
    if efforts:
        from collections import Counter
        print("effort_by_ask       ", dict(Counter(f"{w}:{e}{'*' if auto else ''}" for w, e, auto in efforts)))


if __name__ == "__main__":
    root = sys.argv[1]
    if not glob.glob(f"{root}/*/logs/run-*.jsonl"):
        root = sorted(glob.glob(root + "-*"))[-1]
    main(root)