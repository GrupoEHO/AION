import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import PomodoroTimer from "../src/02_pomodoro_timer";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("02_pomodoro_timer", () => {
  it("decrements timer on ticks and updates percentage", () => {
    vi.useFakeTimers();
    render(<PomodoroTimer />);
    fireEvent.click(screen.getByTestId("btn-start"));
    act(() => {
      vi.advanceTimersByTime(3000);
    });
    expect(screen.getByTestId("clock").textContent).toBe("00:07");
    expect(screen.getByTestId("pct").textContent).toBe("70%");
    expect(screen.queryByTestId("modal")).toBeNull();
  });
});
