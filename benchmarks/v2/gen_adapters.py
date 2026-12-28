#!/usr/bin/env python3
"""Generate AION, React+TS, and Flutter test adapters from neutral v2 contracts.

Reads every ``benchmarks/v2/tasks/<task>/contract.json`` and writes:
  - ``benchmarks/v2/generated/aion/<task>.sim.json``
  - ``benchmarks/v2/generated/react/<task>.test.tsx``
  - ``benchmarks/v2/generated/flutter/<task>_test.dart``
  - ``benchmarks/v2/generated/prompts/<task>.md`` (prompt + element table only)

Zero third-party dependencies. Works identically on macOS, Linux, and Windows.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent
TASKS_DIR = ROOT / "tasks"
OUT_DIR = ROOT / "generated"

# Matches the widget/component naming used by the v1 harnesses.
FLUTTER_APP_CLASSES = {
    "01_expense_tracker": "ExpenseTrackerApp",
    "02_pomodoro_timer": "PomodoroTimerApp",
    "03_multi_screen_crm": "MultiScreenCrmApp",
    "04_remote_api_dashboard": "RemoteApiDashboardApp",
    "05_offline_sqlite_notes": "OfflineNotesApp",
    "06_canvas_pixel_sketch": "CanvasSketchpadApp",
}

REACT_COMPONENT_NAMES = {
    "01_expense_tracker": "ExpenseTracker",
    "02_pomodoro_timer": "PomodoroTimer",
    "03_multi_screen_crm": "MultiScreenCrm",
    "04_remote_api_dashboard": "RemoteApiDashboard",
    "05_offline_sqlite_notes": "OfflineNotes",
    "06_canvas_pixel_sketch": "CanvasSketchpad",
}


def pascal_from_task(task_id: str) -> str:
    stripped = re.sub(r"^\d+_", "", task_id)
    return "".join(part.capitalize() for part in stripped.split("_") if part)


def ts_str(value: Any) -> str:
    return json.dumps(str(value), ensure_ascii=False)


def dart_str(value: Any) -> str:
    s = str(value).replace("\\", "\\\\").replace("'", "\\'").replace("$", "\\$")
    return f"'{s}'"


def render_aion_sim(contract: dict[str, Any]) -> str:
    steps: list[dict[str, Any]] = [{"event": "init"}]
    for step in contract.get("steps", []):
        if "input" in step:
            steps.append({"change": f"#N_{step['input']}", "value": step["value"]})
        elif "select" in step:
            steps.append({"change": f"#N_{step['select']}", "value": step["value"]})
        elif "click" in step:
            entry: dict[str, Any] = {"tap": f"#N_{step['click']}"}
            if "x" in step:
                entry["x"] = step["x"]
            if "y" in step:
                entry["y"] = step["y"]
            steps.append(entry)
        elif "drag" in step:
            steps.append(
                {
                    "drag": f"#N_{step['drag']}",
                    "x": step["x"],
                    "y": step["y"],
                }
            )
        elif "advance_seconds" in step:
            steps.append({"tick": step["advance_seconds"]})
        else:
            raise ValueError(f"Unsupported step in contract: {step!r}")

    assertions: dict[str, Any] = {}
    storage_not_contains: list[str] = []
    for exp in contract.get("expect", []):
        if "storage_not_contains" in exp:
            storage_not_contains.append(str(exp["storage_not_contains"]))
            continue
        el = exp["element"]
        node = f"#N_{el}"
        if "text_contains" in exp:
            assertions[f"text_contains:{node}"] = exp["text_contains"]
        elif "value" in exp:
            assertions[f"value:{node}"] = exp["value"]
        elif "visible" in exp:
            assertions[f"visible:{node}"] = bool(exp["visible"])
        elif "enabled" in exp:
            assertions[f"enabled:{node}"] = bool(exp["enabled"])
        elif "count" in exp:
            assertions[f"count:{node}"] = int(exp["count"])
        else:
            raise ValueError(f"Unsupported expect in contract: {exp!r}")

    if storage_not_contains:
        assertions["storage_not_contains"] = (
            storage_not_contains[0]
            if len(storage_not_contains) == 1
            else storage_not_contains
        )

    payload: dict[str, Any] = {"steps": steps, "assert": assertions}
    return json.dumps(payload, indent=2, ensure_ascii=False) + "\n"


def render_react_test(task_id: str, contract: dict[str, Any]) -> str:
    component = REACT_COMPONENT_NAMES.get(task_id, pascal_from_task(task_id))
    uses_timers = any("advance_seconds" in s for s in contract.get("steps", []))

    imports = ["cleanup", "fireEvent", "render", "screen"]
    if uses_timers:
        imports.insert(0, "act")
    vitest_imports = ["afterEach", "describe", "expect", "it"]
    if uses_timers:
        vitest_imports.append("vi")

    lines = [
        f"// Auto-generated from benchmarks/v2/tasks/{task_id}/contract.json — do not edit by hand.",
        f'import {{ {", ".join(imports)} }} from "@testing-library/react";',
        f'import {{ {", ".join(vitest_imports)} }} from "vitest";',
        f'import {component} from "../src/{task_id}";',
        "",
        "afterEach(() => {",
        "  cleanup();",
        "  localStorage.clear();",
    ]
    if uses_timers:
        lines.append("  vi.useRealTimers();")
    lines += [
        "});",
        "",
        f'describe("{task_id}", () => {{',
        '  it("satisfies neutral v2 contract", () => {',
    ]
    if uses_timers:
        lines.append("    vi.useFakeTimers();")
    lines.append(f"    render(<{component} />);")

    for step in contract.get("steps", []):
        if "input" in step:
            lines.append(
                f"    fireEvent.change(screen.getByTestId({ts_str(step['input'])}), "
                f"{{ target: {{ value: {ts_str(step['value'])} }} }});"
            )
        elif "select" in step:
            lines.append(
                f"    fireEvent.change(screen.getByTestId({ts_str(step['select'])}), "
                f"{{ target: {{ value: {ts_str(step['value'])} }} }});"
            )
        elif "click" in step:
            if "x" in step or "y" in step:
                coords = []
                if "x" in step:
                    coords.append(f"clientX: {step['x']}")
                if "y" in step:
                    coords.append(f"clientY: {step['y']}")
                lines.append(
                    f"    fireEvent.click(screen.getByTestId({ts_str(step['click'])}), "
                    f"{{ {', '.join(coords)} }});"
                )
            else:
                lines.append(
                    f"    fireEvent.click(screen.getByTestId({ts_str(step['click'])}));"
                )
        elif "drag" in step:
            lines.append(
                f"    fireEvent.mouseMove(screen.getByTestId({ts_str(step['drag'])}), "
                f"{{ clientX: {step['x']}, clientY: {step['y']}, buttons: 1 }});"
            )
        elif "advance_seconds" in step:
            ms = int(step["advance_seconds"]) * 1000
            lines.append("    act(() => {")
            lines.append(f"      vi.advanceTimersByTime({ms});")
            lines.append("    });")

    lines.append("")
    for exp in contract.get("expect", []):
        if "storage_not_contains" in exp:
            needle = ts_str(exp["storage_not_contains"])
            lines.append(
                '    const stored = Object.keys(localStorage).map((k) => localStorage.getItem(k) || "").join(" ");'
            )
            lines.append(f"    expect(stored).not.toContain({needle});")
            continue
        el = ts_str(exp["element"])
        if "text_contains" in exp:
            lines.append(
                f'    expect(screen.getByTestId({el}).textContent ?? "").toContain({ts_str(exp["text_contains"])});'
            )
        elif "value" in exp:
            lines.append(
                f"    expect((screen.getByTestId({el}) as HTMLInputElement | HTMLSelectElement).value).toBe({ts_str(exp['value'])});"
            )
        elif "visible" in exp:
            if exp["visible"]:
                lines.append(f"    expect(screen.queryByTestId({el})).not.toBeNull();")
            else:
                lines.append(f"    expect(screen.queryByTestId({el})).toBeNull();")
        elif "enabled" in exp:
            expected_disabled = "false" if exp["enabled"] else "true"
            lines.append(
                f"    expect((screen.getByTestId({el}) as HTMLButtonElement | HTMLInputElement).disabled).toBe({expected_disabled});"
            )
        elif "count" in exp:
            count = int(exp["count"])
            if count == 0:
                lines.append(f"    expect(screen.queryAllByTestId({el})).toHaveLength(0);")
            else:
                lines.append(f"    expect(screen.getAllByTestId({el})).toHaveLength({count});")

    lines += ["  });", "});", ""]
    return "\n".join(lines)


def render_flutter_test(task_id: str, contract: dict[str, Any]) -> str:
    app_class = FLUTTER_APP_CLASSES.get(task_id, f"{pascal_from_task(task_id)}App")
    uses_helpers = set()
    for exp in contract.get("expect", []):
        if "text_contains" in exp:
            uses_helpers.add("text_contains")
        if "value" in exp:
            uses_helpers.add("value")
        if "enabled" in exp:
            uses_helpers.add("enabled")

    lines = [
        f"// Auto-generated from benchmarks/v2/tasks/{task_id}/contract.json — do not edit by hand.",
        "import 'package:flutter/material.dart';",
        "import 'package:flutter_test/flutter_test.dart';",
        f"import 'package:aion_flutter_benchmark/{task_id}.dart';",
        "",
    ]

    if "text_contains" in uses_helpers:
        lines += [
            "String _elementText(WidgetTester tester, String id) {",
            "  final target = find.byKey(Key(id));",
            "  final widget = tester.widget(target);",
            "  if (widget is Text) return widget.data ?? widget.textSpan?.toPlainText() ?? '';",
            "  final texts = tester.widgetList<Text>(find.descendant(of: target, matching: find.byType(Text)));",
            "  return texts.map((t) => t.data ?? t.textSpan?.toPlainText() ?? '').join(' ');",
            "}",
            "",
        ]
    if "value" in uses_helpers:
        lines += [
            "String _elementValue(WidgetTester tester, String id) {",
            "  final target = find.byKey(Key(id));",
            "  final widget = tester.widget(target);",
            "  if (widget is EditableText) return widget.controller.text;",
            "  if (widget is TextField) return widget.controller?.text ?? '';",
            "  if (widget is TextFormField) return widget.controller?.text ?? '';",
            "  if (widget is DropdownButton) return widget.value?.toString() ?? '';",
            "  if (widget is DropdownButtonFormField) return widget.initialValue?.toString() ?? '';",
            "  final editable = find.descendant(of: target, matching: find.byType(EditableText));",
            "  if (editable.evaluate().isNotEmpty) {",
            "    return tester.widget<EditableText>(editable.first).controller.text;",
            "  }",
            "  return '';",
            "}",
            "",
        ]
    if "enabled" in uses_helpers:
        lines += [
            "bool _elementEnabled(WidgetTester tester, String id) {",
            "  final widget = tester.widget(find.byKey(Key(id)));",
            "  if (widget is ButtonStyleButton) return widget.onPressed != null;",
            "  if (widget is IconButton) return widget.onPressed != null;",
            "  if (widget is TextField) return widget.enabled ?? true;",
            "  return true;",
            "}",
            "",
        ]

    lines += [
        "void main() {",
        f"  testWidgets('{task_id} satisfies neutral v2 contract', (tester) async {{",
        f"    await tester.pumpWidget(const {app_class}());",
        "",
    ]

    for step in contract.get("steps", []):
        if "input" in step:
            lines.append(
                f"    await tester.enterText(find.byKey(const Key({dart_str(step['input'])})), {dart_str(step['value'])});"
            )
            lines.append("    await tester.pump();")
        elif "select" in step:
            # Opens the dropdown and picks the option whose value/text matches.
            lines.append(
                f"    await tester.tap(find.byKey(const Key({dart_str(step['select'])})));"
            )
            lines.append("    await tester.pumpAndSettle();")
            lines.append(
                f"    await tester.tap(find.text({dart_str(step['value'])}).last);"
            )
            lines.append("    await tester.pumpAndSettle();")
        elif "click" in step:
            key = dart_str(step["click"])
            if "x" in step or "y" in step:
                x = step.get("x", 0)
                y = step.get("y", 0)
                lines.append(
                    f"    await tester.tapAt(tester.getTopLeft(find.byKey(const Key({key}))) + const Offset({x}, {y}));"
                )
            else:
                lines.append(f"    await tester.tap(find.byKey(const Key({key})));")
            lines.append("    await tester.pump();")
        elif "drag" in step:
            key = dart_str(step["drag"])
            x = step["x"]
            y = step["y"]
            lines.append(
                f"    await tester.tapAt(tester.getTopLeft(find.byKey(const Key({key}))) + const Offset({x}, {y}));"
            )
            lines.append("    await tester.pump();")
        elif "advance_seconds" in step:
            n = int(step["advance_seconds"])
            lines.append(f"    await tester.pump(const Duration(seconds: {n}));")

    lines.append("")
    for exp in contract.get("expect", []):
        if "storage_not_contains" in exp:
            lines.append(
                f"    // TODO(v2-runner): verify persistent storage does not contain {dart_str(exp['storage_not_contains'])}."
            )
            continue
        el = dart_str(exp["element"])
        if "text_contains" in exp:
            lines.append(
                f"    expect(_elementText(tester, {el}), contains({dart_str(exp['text_contains'])}));"
            )
        elif "value" in exp:
            lines.append(
                f"    expect(_elementValue(tester, {el}), equals({dart_str(exp['value'])}));"
            )
        elif "visible" in exp:
            matcher = "findsOneWidget" if exp["visible"] else "findsNothing"
            lines.append(f"    expect(find.byKey(const Key({el})), {matcher});")
        elif "enabled" in exp:
            expected = "isTrue" if exp["enabled"] else "isFalse"
            lines.append(f"    expect(_elementEnabled(tester, {el}), {expected});")
        elif "count" in exp:
            count = int(exp["count"])
            matcher = "findsNothing" if count == 0 else f"findsNWidgets({count})"
            lines.append(f"    expect(find.byKey(const Key({el})), {matcher});")

    lines += ["  });", "}", ""]
    return "\n".join(lines)


def render_solver_prompt(prompt_md: str, contract: dict[str, Any]) -> str:
    rows = [
        "",
        "## Element Table",
        "",
        "| Element id | Description |",
        "| :--- | :--- |",
    ]
    for el_id, desc in contract.get("elements", {}).items():
        rows.append(f"| `{el_id}` | {desc} |")
    rows.append("")
    return prompt_md.rstrip() + "\n" + "\n".join(rows)


def generate_all(check_only: bool = False) -> int:
    task_dirs = sorted(p for p in TASKS_DIR.iterdir() if p.is_dir())
    if not task_dirs:
        print(f"No tasks found in {TASKS_DIR}", file=sys.stderr)
        return 1

    mismatches: list[Path] = []
    written = 0

    for task_dir in task_dirs:
        task_id = task_dir.name
        contract = json.loads((task_dir / "contract.json").read_text(encoding="utf-8"))
        prompt_md = (task_dir / "prompt.md").read_text(encoding="utf-8")

        outputs = {
            OUT_DIR / "aion" / f"{task_id}.sim.json": render_aion_sim(contract),
            OUT_DIR / "react" / f"{task_id}.test.tsx": render_react_test(task_id, contract),
            OUT_DIR / "flutter" / f"{task_id}_test.dart": render_flutter_test(task_id, contract),
            OUT_DIR / "prompts" / f"{task_id}.md": render_solver_prompt(prompt_md, contract),
        }

        for path, content in outputs.items():
            if check_only:
                if not path.exists() or path.read_text(encoding="utf-8") != content:
                    mismatches.append(path)
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8")
                written += 1

    if check_only:
        if mismatches:
            for m in mismatches:
                print(f"OUT OF DATE: {m.relative_to(ROOT)}", file=sys.stderr)
            return 1
        print(f"OK: {len(task_dirs)} tasks up to date.")
        return 0

    print(f"Generated {written} files for {len(task_dirs)} tasks in {OUT_DIR.relative_to(ROOT)}/.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="Verify generated files match contract.json without writing.",
    )
    args = parser.parse_args()
    return generate_all(check_only=args.check)


if __name__ == "__main__":
    raise SystemExit(main())
