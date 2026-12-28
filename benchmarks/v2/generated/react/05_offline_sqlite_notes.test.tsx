// Auto-generated from benchmarks/v2/tasks/05_offline_sqlite_notes/contract.json — do not edit by hand.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import OfflineNotes from "../src/05_offline_sqlite_notes";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("05_offline_sqlite_notes", () => {
  it("satisfies neutral v2 contract", () => {
    render(<OfflineNotes />);
    fireEvent.change(screen.getByTestId("note_input"), { target: { value: "Comprar leche" } });
    fireEvent.click(screen.getByTestId("add_button"));
    fireEvent.click(screen.getByTestId("add_button"));
    fireEvent.change(screen.getByTestId("note_input"), { target: { value: "Revisar PR" } });
    fireEvent.click(screen.getByTestId("add_button"));

    expect(screen.getByTestId("count_label").textContent ?? "").toContain("2");
    expect(screen.getAllByTestId("note_row")).toHaveLength(2);
    expect((screen.getByTestId("note_input") as HTMLInputElement | HTMLSelectElement).value).toBe("");
  });
});
