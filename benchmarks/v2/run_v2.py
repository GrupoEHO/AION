#!/usr/bin/env python3
"""Cross-platform evaluator for AION Benchmark v2 submissions.

Fixes key methodological issues from v1:
  - Uses generated neutral `sim.json` contracts (observable view assertions +
    `storage_not_contains`) instead of internal signal names.
  - Enforces `sim_ok = False` and `layout_ok = False` whenever `compile_ok = False`
    (so broken programs can never be reported as passing simulation).
  - Reports the tokenizer method honestly (`tiktoken:<encoding>` when installed,
    or `bytes_div_4_estimate` when unavailable).
"""

from __future__ import annotations

import argparse
import json
import math
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent
GEN_AION_DIR = ROOT / "generated" / "aion"
TASKS_DIR = ROOT / "tasks"


def count_tokens(text: str, encoding_name: str) -> tuple[int, str]:
    try:
        import tiktoken  # type: ignore

        enc = tiktoken.get_encoding(encoding_name)
        return len(enc.encode(text)), f"tiktoken:{encoding_name}"
    except Exception:
        return math.ceil(len(text.encode("utf-8")) / 4), "bytes_div_4_estimate"


def mcp_call(aion_bin: str, tool_name: str, arguments: dict[str, Any]) -> dict[str, Any]:
    init_req = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "aion-bench-v2", "version": "1.0.0"},
            },
        }
    )
    tool_req = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": tool_name, "arguments": arguments},
        }
    )
    proc = subprocess.run(
        [aion_bin, "mcp"],
        input=f"{init_req}\n{tool_req}\n",
        text=True,
        capture_output=True,
        timeout=60,
        check=False,
    )
    for line in reversed(proc.stdout.splitlines()):
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if msg.get("id") == 2:
            content = msg.get("result", {}).get("content", [])
            if content and "text" in content[0]:
                return json.loads(content[0]["text"])
            return msg.get("result", {})
    raise RuntimeError(f"MCP call `{tool_name}` failed (rc={proc.returncode}): {proc.stderr[:400]}")


def evaluate_task(
    aion_bin: str,
    task_id: str,
    submission_path: Path,
    encoding_name: str,
) -> dict[str, Any]:
    sim_path = GEN_AION_DIR / f"{task_id}.sim.json"
    if not submission_path.exists():
        return {
            "task": task_id,
            "present": False,
            "compile_ok": False,
            "layout_ok": False,
            "sim_ok": False,
        }

    source = submission_path.read_text(encoding="utf-8")
    tok_count, tok_method = count_tokens(source, encoding_name)

    check_proc = subprocess.run(
        [aion_bin, "check", str(submission_path)],
        text=True,
        capture_output=True,
        timeout=60,
        check=False,
    )
    try:
        check_json = json.loads(check_proc.stdout)
    except json.JSONDecodeError:
        check_json = {"ok": False, "errors": [{"message": check_proc.stderr.strip()}]}

    compile_ok = bool(check_json.get("ok")) and check_proc.returncode == 0
    errors = len(check_json.get("errors", []))
    warnings = len(check_json.get("warnings", []))

    # Never report layout_ok or sim_ok as True when compilation/checking failed.
    if not compile_ok:
        return {
            "task": task_id,
            "present": True,
            "compile_ok": False,
            "layout_ok": False,
            "sim_ok": False,
            "errors": errors,
            "warnings": warnings,
            "lines": len(source.splitlines()),
            "tokens": tok_count,
            "tokenizer": tok_method,
            "skipped_reason": "compile_failed",
        }

    mobile_layout = mcp_call(
        aion_bin,
        "aion_layout_tree",
        {"file_path": str(submission_path), "viewport": "mobile"},
    )
    desktop_layout = mcp_call(
        aion_bin,
        "aion_layout_tree",
        {"file_path": str(submission_path), "viewport": "desktop"},
    )
    mob_over = len(mobile_layout.get("overflows", []))
    desk_over = len(desktop_layout.get("overflows", []))
    layout_ok = mob_over == 0 and desk_over == 0

    sim_spec = json.loads(sim_path.read_text(encoding="utf-8"))
    sim_args = {"file_path": str(submission_path), **sim_spec}
    sim_res = mcp_call(aion_bin, "aion_sim", sim_args)
    sim_ok = bool(sim_res.get("ok"))

    return {
        "task": task_id,
        "present": True,
        "compile_ok": compile_ok,
        "layout_ok": layout_ok,
        "sim_ok": sim_ok,
        "errors": errors,
        "warnings": warnings,
        "mobile_overflows": mob_over,
        "desktop_overflows": desk_over,
        "failed_assertions": sim_res.get("failed_assertions", []),
        "lines": len(source.splitlines()),
        "tokens": tok_count,
        "tokenizer": tok_method,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--submissions",
        required=True,
        type=Path,
        help="Directory containing `<task_id>.aion` files.",
    )
    parser.add_argument(
        "--aion-bin",
        default=shutil.which("aion") or "aion",
        help="Path to the `aion` CLI binary.",
    )
    parser.add_argument(
        "--model",
        default="unknown",
        help="Model identifier recorded in the report.",
    )
    parser.add_argument(
        "--encoding",
        default="cl100k_base",
        help="tiktoken encoding name when tiktoken is installed.",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=ROOT / "last_v2_report.json",
        help="Output JSON report path.",
    )
    args = parser.parse_args()

    task_ids = sorted(p.name for p in TASKS_DIR.iterdir() if p.is_dir())
    results = [
        evaluate_task(args.aion_bin, tid, args.submissions / f"{tid}.aion", args.encoding)
        for tid in task_ids
    ]

    report = {
        "timestamp": datetime.now(timezone.utc).isoformat(),
        "model": args.model,
        "submissions_dir": str(args.submissions),
        "total_tasks": len(results),
        "compile_pass": sum(1 for r in results if r["compile_ok"]),
        "layout_pass": sum(1 for r in results if r["layout_ok"]),
        "sim_pass": sum(1 for r in results if r["sim_ok"]),
        "tasks": results,
    }
    args.out.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    print(
        f"compile={report['compile_pass']}/{report['total_tasks']} "
        f"layout={report['layout_pass']}/{report['total_tasks']} "
        f"sim={report['sim_pass']}/{report['total_tasks']} -> {args.out}"
    )
    return 0 if report["sim_pass"] == report["total_tasks"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
