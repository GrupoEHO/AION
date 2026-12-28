// Auto-generated from benchmarks/v2/tasks/02_pomodoro_timer/contract.json — do not edit by hand.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import PomodoroTimer from "../src/02_pomodoro_timer";

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.useRealTimers();
});

describe("02_pomodoro_timer", () => {
  it("satisfies neutral v2 contract", () => {
    vi.useFakeTimers();
    render(<PomodoroTimer />);
    fireEvent.click(screen.getByTestId("start_button"));
    act(() => {
      vi.advanceTimersByTime(3000);
    });

    expect(screen.getByTestId("clock_label").textContent ?? "").toContain("00:07");
    expect(screen.getByTestId("percent_label").textContent ?? "").toContain("70%");
    expect(screen.queryByTestId("completion_dialog")).toBeNull();
  });
});
