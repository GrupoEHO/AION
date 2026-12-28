// Auto-generated from benchmarks/v2/tasks/06_canvas_pixel_sketch/contract.json — do not edit by hand.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import CanvasSketchpad from "../src/06_canvas_pixel_sketch";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("06_canvas_pixel_sketch", () => {
  it("satisfies neutral v2 contract", () => {
    render(<CanvasSketchpad />);
    fireEvent.click(screen.getByTestId("canvas"), { clientX: 40, clientY: 60 });
    fireEvent.click(screen.getByTestId("red_button"));
    fireEvent.mouseMove(screen.getByTestId("canvas"), { clientX: 80, clientY: 90, buttons: 1 });
    fireEvent.click(screen.getByTestId("canvas"), { clientX: 100, clientY: 100 });
    fireEvent.click(screen.getByTestId("undo_button"));

    expect(screen.getByTestId("count_label").textContent ?? "").toContain("2");
    expect(screen.getByTestId("brush_label").textContent ?? "").toContain("#EF4444");
  });
});
