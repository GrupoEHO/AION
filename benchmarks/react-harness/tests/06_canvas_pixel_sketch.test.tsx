import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import CanvasSketchpad from "../src/06_canvas_pixel_sketch";

afterEach(() => cleanup());

describe("06_canvas_pixel_sketch", () => {
  it("records canvas strokes and switches brush color", () => {
    render(<CanvasSketchpad />);
    fireEvent.click(screen.getByTestId("canvas"), { clientX: 40, clientY: 60 });
    fireEvent.click(screen.getByTestId("btn-red"));
    fireEvent.mouseMove(screen.getByTestId("canvas"), { clientX: 80, clientY: 90, buttons: 1 });

    expect(screen.getByTestId("hdr").textContent).toContain("2");
    expect(screen.getByTestId("brush").textContent).toBe("#EF4444");
  });
});
