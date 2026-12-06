import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import OfflineNotes from "../src/05_offline_sqlite_notes";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("05_offline_sqlite_notes", () => {
  it("saves notes locally, clears draft, and updates count", () => {
    render(<OfflineNotes />);
    fireEvent.change(screen.getByTestId("inp-note"), { target: { value: "Comprar leche" } });
    fireEvent.click(screen.getByTestId("btn-add"));
    fireEvent.change(screen.getByTestId("inp-note"), { target: { value: "Revisar PR" } });
    fireEvent.click(screen.getByTestId("btn-add"));

    expect(screen.getByTestId("hdr").textContent).toContain("2");
    expect((screen.getByTestId("inp-note") as HTMLInputElement).value).toBe("");
    expect(screen.getAllByTestId("note-row")).toHaveLength(2);
  });
});
