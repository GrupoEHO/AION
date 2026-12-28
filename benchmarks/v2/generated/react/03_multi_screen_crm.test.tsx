// Auto-generated from benchmarks/v2/tasks/03_multi_screen_crm/contract.json — do not edit by hand.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import MultiScreenCrm from "../src/03_multi_screen_crm";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("03_multi_screen_crm", () => {
  it("satisfies neutral v2 contract", () => {
    render(<MultiScreenCrm />);
    fireEvent.click(screen.getByTestId("tab_add"));
    fireEvent.change(screen.getByTestId("name_input"), { target: { value: "Acme Corp" } });
    fireEvent.change(screen.getByTestId("value_input"), { target: { value: "5000" } });
    fireEvent.click(screen.getByTestId("save_button"));
    fireEvent.change(screen.getByTestId("search_input"), { target: { value: "acme" } });

    expect(screen.getByTestId("total_label").textContent ?? "").toContain("3");
    expect(screen.getByTestId("won_label").textContent ?? "").toContain("1");
    expect(screen.getAllByTestId("lead_row")).toHaveLength(1);
    expect(screen.queryByTestId("search_input")).not.toBeNull();
  });
});
