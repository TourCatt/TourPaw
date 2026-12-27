#!/usr/bin/env python3
"""Fixed benchmark for sayhand's Bailian DeepSeek experience.

Runs real Bailian requests against the existing deterministic sim scenes (no real
mouse/keyboard input) and parses the JSONL log for the same metrics every stage:
success, first-action latency, total task time, duplicate actions, cost, and
ambient-sentence false triggers through the local intent gate (when available).

Usage (from repo root):
  python bench/run.py --label stage0-baseline
  python bench/run.py --label stage1 --compare bench/results/stage0-baseline.json
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BENCH = ROOT / "bench"

NON_ACTION = {
    "done", "wait", "task", "take_note", "look_closer", "look_back", "switch_display",
    "ask_confirm", "reply", "draw", "label", "edit_text", "move_mark", "erase",
    "restyle", "show_again", "pause", "release",
}


def action_name(desc) -> str:
    # call 事件里部分动作是对象（如 {"name":"ask_confirm","chars":44}），先把名字取出来再判断是否属于 NON_ACTION。
    if isinstance(desc, dict):
        return str(desc.get("name") or "")
    return str(desc).split("(", 1)[0].strip()


def read_jsonl(path: Path):
    out = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            out.append(json.loads(line))
        except json.JSONDecodeError:
            pass
    return out


def analyze_log(events, task):
    said = next((e for e in events if e.get("ev") == "said"), None)
    t0 = said.get("t") if said else None
    partials = [e for e in events if e.get("ev") == "partial"]
    first_partial = partials[0] if partials else None
    speech_span_ms = (said.get("t") - first_partial.get("t")) if first_partial and said else task.get("speech_ms", 0)
    asks = [e for e in events if e.get("ev") == "ask"]
    calls = [e for e in events if e.get("ev") == "call"]
    answers = [e for e in events if e.get("ev") == "answered"]
    steps = [e for e in events if e.get("ev") == "step"]
    exits = [e for e in events if e.get("ev") == "exit"]

    first_call = None
    for c in calls:
        act = c.get("action", "")
        if action_name(act) not in NON_ACTION and str(act) not in ("", "null", "None"):
            first_call = c
            break
    first_action_ms = (first_call["t"] - t0) if first_call and t0 is not None else None
    # 从开口（首个半句转写）起算的首动作延迟；没有流式 partial 的旧基线按任务标注的模拟语音跨度补上。
    if first_call and first_partial:
        first_action_from_speech_ms = first_call["t"] - first_partial["t"]
    elif first_action_ms is not None:
        first_action_from_speech_ms = first_action_ms + float(speech_span_ms or 0)
    else:
        first_action_from_speech_ms = None

    done_ans = None
    for a in answers:
        if "done" in (a.get("calls") or []):
            done_ans = a
            break
    end_t = done_ans["t"] if done_ans else (exits[-1]["t"] if exits else (events[-1]["t"] if events else None))
    total_ms = (end_t - t0) if end_t is not None and t0 is not None else None
    if end_t is not None and first_partial:
        total_from_speech_ms = end_t - first_partial["t"]
    elif total_ms is not None:
        total_from_speech_ms = total_ms + float(speech_span_ms or 0)
    else:
        total_from_speech_ms = None

    # --- 延迟体感（本轮）：开口 → 反馈 / 开口 → 首动作 / 开口 → 完成 ---
    # 开口事件：新构建在仿真首个 40ms 人声块到来时记 voice_onset；旧日志没有该事件时退回
    # sim_parts_start / 首个半句（旧口径，便于对照旧基线）。
    onsets = [e for e in events if e.get("ev") == "voice_onset"]
    onset = onsets[0] if onsets else None
    if onset is not None:
        onset_t = onset["t"]
        onset_source = "voice_onset"
    else:
        starts = [e for e in events if e.get("ev") == "sim_parts_start"]
        if starts:
            onset_t = starts[0]["t"]
            onset_source = "sim_parts_start"
        elif first_partial:
            onset_t = first_partial["t"]
            onset_source = "first_partial"
        else:
            onset_t = None
            onset_source = None
    huds = [e for e in events if e.get("ev") == "hud_state"]
    first_feedback = next((e for e in huds if e.get("voice") or e.get("status") == "hearing"), None)
    first_shown = next((e for e in huds if str(e.get("action", "")).startswith("正在")), None)
    onset_to_feedback_ms = (first_feedback["t"] - onset_t) if first_feedback and onset_t is not None else None
    onset_to_first_action_ms = (first_call["t"] - onset_t) if first_call and onset_t is not None else None
    onset_to_action_shown_ms = (first_shown["t"] - onset_t) if first_shown and onset_t is not None else None
    decided_to_shown_ms = (first_shown["t"] - first_call["t"]) if first_shown and first_call else None
    partial_to_first_action_ms = (first_call["t"] - first_partial["t"]) if first_call and first_partial else None
    partial_to_feedback_ms = (first_feedback["t"] - first_partial["t"]) if first_feedback and first_partial else None
    total_from_onset_ms = (end_t - onset_t) if end_t is not None and onset_t is not None else None
    status_sequence = []
    for e in huds:
        st = e.get("status")
        if st and (not status_sequence or status_sequence[-1] != st):
            status_sequence.append(st)
    step_statuses = set(status_sequence)
    statuses_ok = {"thinking", "executing", "done"}.issubset(step_statuses) if huds else None
    action_shown_before_done = bool(first_shown and end_t is not None and first_shown["t"] <= end_t)

    # duplicate action: same action string executed again after an earlier attempt of it succeeded
    succeeded = set()
    duplicates = 0
    dup_details = []
    for s in steps:
        act = str(s.get("action", ""))
        ok = str(s.get("result", "")).startswith("Done")
        if act in succeeded:
            duplicates += 1
            dup_details.append(act)
        if ok:
            succeeded.add(act)

    state = task.get("state") or "desktop"
    for e in events:
        if e.get("ev") == "sim":
            # 未命中的 hotkey 等动作会记 to=null，但模拟画面保持原状态，不能把终态冲成 null。
            to = e.get("to")
            if isinstance(to, str) and to:
                state = to
    expect_steps = task.get("expect_step_contains") or []
    step_actions = [str(s.get("action", "")) for s in steps]
    steps_ok = all(any(needle in a for a in step_actions) for needle in expect_steps)
    success = state == task["expect_final"] and steps_ok and bool(done_ans)
    cost = float(exits[-1].get("usd", 0.0)) if exits else sum(float(a.get("usd", 0.0)) for a in answers)
    return {
        "success": success,
        "final_state": state,
        "first_action_ms": round(first_action_ms, 1) if first_action_ms is not None else None,
        "first_action_from_speech_ms": round(first_action_from_speech_ms, 1) if first_action_from_speech_ms is not None else None,
        "speech_span_ms": round(speech_span_ms, 1) if speech_span_ms is not None else None,
        "partials_seen": len(partials),
        "early_actions": sum(1 for e in events if e.get("ev") == "early_action"),
        "early_done": sum(1 for e in events if e.get("ev") == "early_done"),
        "early_complete": sum(1 for e in events if e.get("ev") == "early_complete"),
        "total_ms": round(total_ms, 1) if total_ms is not None else None,
        "total_from_speech_ms": round(total_from_speech_ms, 1) if total_from_speech_ms is not None else None,
        # 本轮延迟体感指标
        "onset_source": onset_source,
        "onset_to_feedback_ms": round(onset_to_feedback_ms, 1) if onset_to_feedback_ms is not None else None,
        "onset_to_first_action_ms": round(onset_to_first_action_ms, 1) if onset_to_first_action_ms is not None else None,
        "onset_to_action_shown_ms": round(onset_to_action_shown_ms, 1) if onset_to_action_shown_ms is not None else None,
        "decided_to_shown_ms": round(decided_to_shown_ms, 1) if decided_to_shown_ms is not None else None,
        "partial_to_first_action_ms": round(partial_to_first_action_ms, 1) if partial_to_first_action_ms is not None else None,
        "partial_to_feedback_ms": round(partial_to_feedback_ms, 1) if partial_to_feedback_ms is not None else None,
        "total_from_onset_ms": round(total_from_onset_ms, 1) if total_from_onset_ms is not None else None,
        "status_sequence": status_sequence,
        "step_statuses_ok": statuses_ok,
        "action_shown_before_done": action_shown_before_done,
        "hud_events": len(huds),
        "duplicates": duplicates,
        "duplicate_details": dup_details,
        "actions": steps,
        "vision_requests": sum(1 for a in asks if int(a.get("images") or 0) > 0),
        "quick_requests": sum(1 for a in asks if int(a.get("images") or 0) == 0),
        "answered_done": bool(done_ans),
        "confirm_asked": sum(1 for e in events if e.get("ev") == "confirm_asked"),
        "confirm_answered": sum(1 for e in events if e.get("ev") == "confirm_answer"),
        "cost_usd": round(cost, 6),
        "events": len(events),
    }


def transport_only_failure(events):
    """No model answer at all, only connection/TLS errors -> rerun the task (network noise, not a model result)."""
    if not events:
        return True
    failed = [e for e in events if e.get("ev") == "ask_failed"]
    if not failed:
        return False
    answered = [e for e in events if e.get("ev") in ("answered", "call")]
    if answered:
        return False
    text = " ".join(str(e.get("error", "")) for e in failed).lower()
    needles = ("connection", "broken pipe", "handshake", "timed out", "reset", "os error", "eof", "sendrequest", "connect")
    return any(n in text for n in needles)


def run_task_once(exe: Path, task, attempt_dir: Path, settings_src: Path):
    (attempt_dir / "logs").mkdir(parents=True, exist_ok=True)
    settings = attempt_dir / "settings.toml"
    shutil.copyfile(settings_src, settings)
    cmd = [
        str(exe), "run",
        "--sim", str((ROOT / task["sim"]).resolve()),
        "--once", str(task.get("max_secs", 45)),
        "--config", str(settings),
    ]
    if task.get("say_parts"):
        cmd += ["--say-parts", "|".join(task["say_parts"])]
    else:
        cmd += ["--say", task["say"]]
    if task.get("auto_confirm"):
        cmd += ["--auto-confirm"]
    if task.get("state"):
        cmd += ["--state", task["state"]]
    env = dict(os.environ)
    env.pop("SAYHAND_GUI_SELFTEST", None)
    t = time.time()
    try:
        proc = subprocess.run(cmd, cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=task.get("max_secs", 45) + 20, env=env)
        out, err, code, timed_out = proc.stdout, proc.stderr, proc.returncode, False
    except subprocess.TimeoutExpired as e:
        out = (e.stdout or "") if isinstance(e.stdout, str) else (e.stdout or b"").decode("utf-8", "replace")
        err = (e.stderr or "") if isinstance(e.stderr, str) else (e.stderr or b"").decode("utf-8", "replace")
        code, timed_out = -9, True
    logs = sorted((attempt_dir / "logs").glob("run-*.jsonl"), key=lambda p: p.stat().st_mtime)
    events = read_jsonl(logs[-1]) if logs else []
    m = analyze_log(events, task) if events else {
        "success": False, "final_state": None, "first_action_ms": None, "first_action_from_speech_ms": None,
        "speech_span_ms": None, "partials_seen": 0, "early_actions": 0, "early_done": 0, "early_complete": 0,
        "total_ms": None, "total_from_speech_ms": None,
        "onset_source": None, "onset_to_feedback_ms": None, "onset_to_first_action_ms": None,
        "onset_to_action_shown_ms": None, "decided_to_shown_ms": None, "partial_to_first_action_ms": None,
        "partial_to_feedback_ms": None, "total_from_onset_ms": None, "status_sequence": [],
        "step_statuses_ok": None, "action_shown_before_done": False, "hud_events": 0,
        "duplicates": 0, "duplicate_details": [], "actions": [], "vision_requests": 0,
        "quick_requests": 0, "answered_done": False, "confirm_asked": 0, "confirm_answered": 0,
        "cost_usd": 0.0, "events": 0,
    }
    m.update({
        "id": task["id"], "kind": task.get("kind", ""), "say": task["say"], "expect_final": task["expect_final"],
        "say_parts": task.get("say_parts", []), "speech_ms": task.get("speech_ms", 0),
        "auto_confirm": bool(task.get("auto_confirm")),
        "exit_code": code, "timed_out": timed_out, "wall_s": round(time.time() - t, 2),
        "log": str(logs[-1].relative_to(ROOT)) if logs else None,
        "stdout_tail": "\n".join(out.splitlines()[-12:]),
        "stderr_tail": "\n".join(err.splitlines()[-6:]),
    })
    return m, events


def run_task(exe: Path, task, run_root: Path, settings_src: Path, attempts=3):
    total_cost = 0.0
    errors = []
    m = None
    for attempt in range(1, attempts + 1):
        d = run_root / task["id"] if attempt == 1 else run_root / task["id"] / f"attempt{attempt}"
        if attempt > 1:
            time.sleep(1.5)
        m, events = run_task_once(exe, task, d, settings_src)
        total_cost += m["cost_usd"]
        if not transport_only_failure(events):
            m["attempts"] = attempt
            m["attempt_errors"] = errors
            m["attempt_cost_usd"] = round(total_cost, 6)
            return m
        errors.append("transport-only failure: " + "; ".join(str(e.get("error", ""))[:120] for e in events if e.get("ev") == "ask_failed"))
        time.sleep(1.5)
    m["attempts"] = attempts
    m["attempt_errors"] = errors
    m["transport_failed"] = True
    m["attempt_cost_usd"] = round(total_cost, 6)
    return m


def eval_gate(exe: Path, cfg_path: Path, file_path: Path, mode: str | None = None, wake_word: str | None = None):
    """Returns (supported, accepted, total, lines) from `sayhand gate-check`."""
    cmd = [str(exe), "gate-check", "--config", str(cfg_path), "--file", str(file_path)]
    if mode:
        cmd += ["--mode", mode]
    if wake_word:
        cmd += ["--wake-word", wake_word]
    try:
        proc = subprocess.run(cmd, cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=20)
    except Exception as e:  # noqa: BLE001
        return {"supported": False, "error": str(e), "accepted": None, "total": None, "lines": []}
    if proc.returncode != 0:
        return {"supported": False, "error": (proc.stderr or proc.stdout).strip()[-300:], "accepted": None, "total": None, "lines": []}
    lines = []
    accepted = total = 0
    for line in proc.stdout.splitlines():
        if line.startswith("PASS\t") or line.startswith("DROP\t"):
            verdict, text = line.split("\t", 1)
            total += 1
            if verdict == "PASS":
                accepted += 1
            lines.append({"verdict": verdict, "text": text})
    return {"supported": True, "accepted": accepted, "total": total, "lines": lines}


def gate_metrics(exe: Path, cfg_path: Path):
    ambient = BENCH / "ambient.txt"
    instr = BENCH / "instructions.txt"
    wake_instr = BENCH / "wake_instructions.txt"
    wake_ambient = BENCH / "wake_ambient.txt"
    out = {}
    # baseline: no gate-check subcommand -> the old loudness-only path sends every transcript to the model
    probe = eval_gate(exe, cfg_path, ambient)
    if not probe["supported"]:
        out["gate_available"] = False
        out["gate_note"] = "no local text gate (pre-stage2): every transcript would be submitted"
        try:
            n_amb = len([l for l in ambient.read_text(encoding="utf-8").splitlines() if l.strip()])
            n_ins = len([l for l in instr.read_text(encoding="utf-8").splitlines() if l.strip()])
        except OSError:
            n_amb = n_ins = 0
        out.update({
            "ambient_total": n_amb, "ambient_accepted": n_amb,
            "intent_instructions_total": n_ins, "intent_instructions_accepted": n_ins,
            "false_negatives": 0,
        })
        return out
    out["gate_available"] = True
    out["ambient"] = probe
    out["instructions_intent"] = eval_gate(exe, cfg_path, instr, mode="intent")
    out["wake_instructions"] = eval_gate(exe, cfg_path, wake_instr, mode="wake", wake_word="小助手")
    out["wake_ambient"] = eval_gate(exe, cfg_path, wake_ambient, mode="wake", wake_word="小助手")
    out.update({
        "ambient_total": probe["total"], "ambient_accepted": probe["accepted"],
        "intent_instructions_total": out["instructions_intent"]["total"],
        "intent_instructions_accepted": out["instructions_intent"]["accepted"],
        "false_negatives": (out["instructions_intent"]["total"] or 0) - (out["instructions_intent"]["accepted"] or 0),
        "wake_ambient_total": out["wake_ambient"]["total"], "wake_ambient_accepted": out["wake_ambient"]["accepted"],
        "wake_instructions_total": out["wake_instructions"]["total"], "wake_instructions_accepted": out["wake_instructions"]["accepted"],
    })
    return out


def summarize(tasks, gate):
    ok = [t for t in tasks if t["success"]]
    firsts = [t["first_action_ms"] for t in tasks if t["first_action_ms"] is not None]
    speech_firsts = [t["first_action_from_speech_ms"] for t in tasks if t.get("first_action_from_speech_ms") is not None]
    totals = [t["total_ms"] for t in tasks if t["total_ms"] is not None]
    speech_totals = [t["total_from_speech_ms"] for t in tasks if t.get("total_from_speech_ms") is not None]

    def pick(key):
        return [t[key] for t in tasks if t.get(key) is not None]

    def medmax(vals):
        return (
            round(statistics.median(vals), 1) if vals else None,
            round(max(vals), 1) if vals else None,
        )

    fb = pick("onset_to_feedback_ms")
    ofa = pick("onset_to_first_action_ms")
    pfa = pick("partial_to_first_action_ms")
    tfo = pick("total_from_onset_ms")
    shown = pick("onset_to_action_shown_ms")
    dec_shown = pick("decided_to_shown_ms")
    fb_med, fb_max = medmax(fb)
    ofa_med, ofa_max = medmax(ofa)
    pfa_med, pfa_max = medmax(pfa)
    tfo_med, tfo_max = medmax(tfo)
    shown_med, shown_max = medmax(shown)
    _, dec_shown_max = medmax(dec_shown)
    status_checked = [t for t in tasks if t.get("step_statuses_ok") is not None]
    return {
        "tasks_total": len(tasks),
        "successes": len(ok),
        "success_rate": round(len(ok) / len(tasks), 3) if tasks else 0.0,
        "avg_first_action_ms": round(statistics.mean(firsts), 1) if firsts else None,
        "median_first_action_ms": round(statistics.median(firsts), 1) if firsts else None,
        "avg_first_action_from_speech_ms": round(statistics.mean(speech_firsts), 1) if speech_firsts else None,
        "median_first_action_from_speech_ms": round(statistics.median(speech_firsts), 1) if speech_firsts else None,
        "max_first_action_from_speech_ms": round(max(speech_firsts), 1) if speech_firsts else None,
        "avg_total_ms": round(statistics.mean(totals), 1) if totals else None,
        "median_total_ms": round(statistics.median(totals), 1) if totals else None,
        "avg_total_from_speech_ms": round(statistics.mean(speech_totals), 1) if speech_totals else None,
        "median_total_from_speech_ms": round(statistics.median(speech_totals), 1) if speech_totals else None,
        "max_total_from_speech_ms": round(max(speech_totals), 1) if speech_totals else None,
        # 本轮延迟体感：开口 → 反馈 / 开口 → 首动作 / 开口 → 完成（中位数 + 最差值）
        "samples_onset_to_feedback": len(fb),
        "median_onset_to_feedback_ms": fb_med,
        "max_onset_to_feedback_ms": fb_max,
        "samples_onset_to_first_action": len(ofa),
        "median_onset_to_first_action_ms": ofa_med,
        "max_onset_to_first_action_ms": ofa_max,
        "samples_partial_to_first_action": len(pfa),
        "median_partial_to_first_action_ms": pfa_med,
        "max_partial_to_first_action_ms": pfa_max,
        "samples_total_from_onset": len(tfo),
        "median_total_from_onset_ms": tfo_med,
        "max_total_from_onset_ms": tfo_max,
        "samples_onset_to_action_shown": len(shown),
        "median_onset_to_action_shown_ms": shown_med,
        "max_onset_to_action_shown_ms": shown_max,
        "max_decided_to_shown_ms": dec_shown_max,
        "step_status_ok_tasks": sum(1 for t in status_checked if t.get("step_statuses_ok")),
        "step_status_tasks": len(status_checked),
        "total_hud_events": sum(t.get("hud_events", 0) for t in tasks),
        "total_partials_seen": sum(t.get("partials_seen", 0) for t in tasks),
        "total_early_actions": sum(t.get("early_actions", 0) for t in tasks),
        "total_duplicates": sum(t["duplicates"] for t in tasks),
        "total_cost_usd": round(sum(t["cost_usd"] for t in tasks), 6),
        "total_vision_requests": sum(t["vision_requests"] for t in tasks),
        "total_quick_requests": sum(t["quick_requests"] for t in tasks),
        "ambient_false_triggers": gate.get("ambient_accepted"),
        "ambient_total": gate.get("ambient_total"),
        "intent_false_negatives": gate.get("false_negatives"),
    }


def fmt(v, suffix=""):
    if v is None:
        return "—"
    if isinstance(v, float):
        return f"{v:.3f}".rstrip("0").rstrip(".") + suffix
    return f"{v}{suffix}"


def write_markdown(out_path: Path, result, baseline=None):
    s = result["summary"]
    lines = [f"# 基准结果：{result['label']}", "", f"- 时间：{result['generated']}", f"- exe：`{result['exe']}`（构建时间 {result.get('exe_mtime', '?')}，{result.get('exe_size', '?')} 字节）", ""]
    lines += ["## 汇总", "", "| 指标 | 改前（baseline） | 改后（本次） | 变化 |", "|---|---:|---:|---:|"]
    b = baseline["summary"] if baseline else None
    def row(name, key, unit=""):
        cur = s.get(key)
        old = b.get(key) if b else None
        if b and isinstance(cur, (int, float)) and isinstance(old, (int, float)):
            d = cur - old
            sign = "+" if d > 0 else ""
            delta = f"{sign}{d:.3f}".rstrip("0").rstrip(".") + unit if isinstance(d, float) else f"{sign}{d}{unit}"
        else:
            delta = "—"
        lines.append(f"| {name} | {fmt(old, unit)} | {fmt(cur, unit)} | {delta} |")
    row("成功率", "success_rate")
    row("成功数/总数", "successes")
    row("首个动作平均延迟(整句后,ms)", "avg_first_action_ms")
    row("首个动作中位延迟(整句后,ms)", "median_first_action_ms")
    row("首个动作平均延迟(开口起,ms)", "avg_first_action_from_speech_ms")
    row("首个动作中位延迟(开口起,ms)", "median_first_action_from_speech_ms")
    row("首个动作最差延迟(开口起,ms)", "max_first_action_from_speech_ms")
    row("整任务平均耗时(整句后,ms)", "avg_total_ms")
    row("整任务平均耗时(开口起,ms)", "avg_total_from_speech_ms")
    row("整任务最差耗时(开口起,ms)", "max_total_from_speech_ms")
    # 本轮延迟体感（中位数 / 最差值）
    lines += [
        "",
        "### 延迟体感（开口→反馈 / 开口→首动作 / 开口→完成）",
        "",
        "| 指标 | 值 |",
        "|---|---:|",
        f"| 开口→反馈 中位数(ms) | {fmt(s.get('median_onset_to_feedback_ms'))} |",
        f"| 开口→反馈 最差值(ms) | {fmt(s.get('max_onset_to_feedback_ms'))} |",
        f"| 开口→首动作 中位数(ms) | {fmt(s.get('median_onset_to_first_action_ms'))} |",
        f"| 开口→首动作 最差值(ms) | {fmt(s.get('max_onset_to_first_action_ms'))} |",
        f"| 首半句→首动作 中位数(ms)（口径同旧基线） | {fmt(s.get('median_partial_to_first_action_ms'))} |",
        f"| 首半句→首动作 最差值(ms) | {fmt(s.get('max_partial_to_first_action_ms'))} |",
        f"| 开口→整任务完成 中位数(ms) | {fmt(s.get('median_total_from_onset_ms'))} |",
        f"| 开口→整任务完成 最差值(ms) | {fmt(s.get('max_total_from_onset_ms'))} |",
        f"| 开口→动作显示 中位数(ms) | {fmt(s.get('median_onset_to_action_shown_ms'))} |",
        f"| 动作确定→显示 最差值(ms) | {fmt(s.get('max_decided_to_shown_ms'))} |",
        f"| 步间状态齐全（在想/执行中/完成）任务数 | {s.get('step_status_ok_tasks', 0)}/{s.get('step_status_tasks', 0)} |",
        "",
    ]
    if result.get("rounds"):
        lines += ["### 分轮", "", "| 轮 | 成功 | 开口→反馈中位/最差(ms) | 开口→首动作中位/最差(ms) | 整任务中位/最差(ms) | 花费(USD) |", "|---|---:|---|---|---|---:|"]
        for r in result["rounds"]:
            rs = r["summary"]
            lines.append(f"| {r['round']} | {rs['successes']}/{rs['tasks_total']} | {fmt(rs.get('median_onset_to_feedback_ms'))}/{fmt(rs.get('max_onset_to_feedback_ms'))} | {fmt(rs.get('median_onset_to_first_action_ms'))}/{fmt(rs.get('max_onset_to_first_action_ms'))} | {fmt(rs.get('median_total_from_onset_ms'))}/{fmt(rs.get('max_total_from_onset_ms'))} | {rs['total_cost_usd']:.5f} |")
        lines += ["", "> 汇总行是全部轮次 7×N 次任务合并后的中位数与最差值。", ""]
    row("重复动作次数", "total_duplicates")
    row("环境音误触发(条)", "ambient_false_triggers")
    row("环境音总数", "ambient_total")
    row("真指令误杀(条)", "intent_false_negatives")
    row("估算花费(USD)", "total_cost_usd")
    row("视觉请求数", "total_vision_requests")
    row("纯文本快速请求数", "total_quick_requests")
    row("早动作次数", "total_early_actions")
    lines += ["", "## 分任务", "", "| 轮 | 任务 | 类型 | 指令 | 结果 | 终态 | 开口→反馈(ms) | 开口→首动作(ms) | 开口→显示(ms) | 开口→完成(ms) | 首半句→首动作(ms) | 总耗时(整句后,ms) | 重复 | 状态序列 | 花费(USD) |", "|---|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|---:|"]
    for t in result["tasks"]:
        if t["success"]:
            ok = "成功"
        elif t["timed_out"]:
            ok = "超时"
        else:
            ok = f"失败({t.get('final_state')})"
        seq = "→".join(t.get("status_sequence") or [])
        lines.append(f"| {t.get('round', 1)} | {t['id']} | {t.get('kind','')} | {t['say']} | {ok} | {t.get('final_state')} | {fmt(t.get('onset_to_feedback_ms'))} | {fmt(t.get('onset_to_first_action_ms'))} | {fmt(t.get('onset_to_action_shown_ms'))} | {fmt(t.get('total_from_onset_ms'))} | {fmt(t.get('partial_to_first_action_ms'))} | {fmt(t['total_ms'])} | {t['duplicates']} | {seq} | {t['cost_usd']:.5f} |")
    g = result.get("gate", {})
    if g.get("gate_available"):
        lines += ["", "## 本地门控", ""]
        def gline(label, key):
            x = g.get(key, {})
            lines.append(f"- {label}：通过 {x.get('accepted')}/{x.get('total')}（不通过 {((x.get('total') or 0) - (x.get('accepted') or 0))}）")
        lines.append(f"- 模式 intent（默认）")
        gline("环境音/闲聊句", "ambient")
        gline("真指令句", "instructions_intent")
        lines.append(f"- 模式 wake（唤醒词=小助手）")
        gline("唤醒词开头的指令", "wake_instructions")
        gline("唤醒词开头的闲聊/无指令", "wake_ambient")
    elif g:
        lines += ["", f"## 本地门控", "", f"- 尚未实现（pre-stage2）：无文本门控，{g.get('ambient_total')}/{g.get('ambient_total')} 条环境音都会提交给模型。", ""]
    if baseline:
        lines += ["", f"对照基线：`{baseline['label']}`（{baseline['generated']}）", ""]
    out_path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--label", required=True)
    ap.add_argument("--exe", default=str(ROOT / "target" / "debug" / "sayhand.exe"))
    ap.add_argument("--tasks", default=str(BENCH / "tasks.json"))
    ap.add_argument("--settings", default=str(BENCH / "settings.toml"))
    ap.add_argument("--compare", default=None, help="path to baseline result JSON")
    ap.add_argument("--rounds", type=int, default=1, help="同一组任务完整跑 N 轮（release 验收用 3 轮）")
    ap.add_argument("--out", default=None)
    args = ap.parse_args()

    exe = Path(args.exe)
    if not exe.exists():
        sys.exit(f"exe not found: {exe}")
    tasks = json.loads(Path(args.tasks).read_text(encoding="utf-8"))["tasks"]
    settings_src = Path(args.settings)
    stamp = datetime.now().strftime("%Y%m%d-%H%M%S")
    run_root = BENCH / "runs" / f"{args.label}-{stamp}"
    run_root.mkdir(parents=True, exist_ok=True)

    all_results = []
    round_tasks = []
    for rnd in range(1, max(1, args.rounds) + 1):
        round_root = run_root if args.rounds <= 1 else run_root / f"round{rnd}"
        round_root.mkdir(parents=True, exist_ok=True)
        results = []
        for i, task in enumerate(tasks, 1):
            print(f"[round {rnd}/{args.rounds} {i}/{len(tasks)}] {task['id']}: {task['say']}", flush=True)
            m = run_task(exe, task, round_root, settings_src)
            m["round"] = rnd
            print(f"    success={m['success']} final={m.get('final_state')} fb={m.get('onset_to_feedback_ms')}ms first_onset={m.get('onset_to_first_action_ms')}ms first_partial={m.get('partial_to_first_action_ms')}ms total_onset={m.get('total_from_onset_ms')}ms dup={m['duplicates']} cost=${m['cost_usd']:.5f} attempts={m.get('attempts')}", flush=True)
            results.append(m)
            time.sleep(1.0)
        round_tasks.append((rnd, results))
        all_results.extend(results)
        time.sleep(1.0)

    # gate check with a fresh config dir (uses the same settings as the tasks)
    gate_dir = run_root / "_gate"
    gate_dir.mkdir(exist_ok=True)
    gate_cfg = gate_dir / "settings.toml"
    shutil.copyfile(settings_src, gate_cfg)
    gate = gate_metrics(exe, gate_cfg)

    rounds = []
    if args.rounds > 1:
        for rnd, results in round_tasks:
            rs = summarize(results, gate)
            rounds.append({"round": rnd, "summary": rs})
            print(f"[round {rnd}] success={rs['successes']}/{rs['tasks_total']} fb={rs.get('median_onset_to_feedback_ms')}/{rs.get('max_onset_to_feedback_ms')} onset_first={rs.get('median_onset_to_first_action_ms')}/{rs.get('max_onset_to_first_action_ms')} total={rs.get('median_total_from_onset_ms')}/{rs.get('max_total_from_onset_ms')} cost=${rs['total_cost_usd']:.5f}")

    st = exe.stat()
    result = {
        "label": args.label,
        "generated": datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
        "exe": str(exe),
        "exe_mtime": datetime.fromtimestamp(st.st_mtime).strftime("%Y-%m-%d %H:%M:%S"),
        "exe_size": st.st_size,
        "rounds_requested": args.rounds,
        "tasks": all_results,
        "gate": gate,
        "rounds": rounds,
        "summary": summarize(all_results, gate),
    }
    out = Path(args.out) if args.out else BENCH / "results" / f"{args.label}.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    baseline = json.loads(Path(args.compare).read_text(encoding="utf-8")) if args.compare else None
    md = out.with_suffix(".md")
    write_markdown(md, result, baseline)
    print(f"\nwrote {out}\nwrote {md}")
    print(json.dumps(result["summary"], ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()