import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import MultiScreenCrm from "../src/03_multi_screen_crm";

afterEach(() => cleanup());

describe("03_multi_screen_crm", () => {
  it("navigates to add screen, creates lead, returns and filters", () => {
    render(<MultiScreenCrm />);
    fireEvent.click(screen.getByTestId("tab-add"));
    fireEvent.change(screen.getByTestId("inp-name"), { target: { value: "Acme Corp" } });
    fireEvent.change(screen.getByTestId("inp-val"), { target: { value: "5000" } });
    fireEvent.click(screen.getByTestId("btn-save"));

    fireEvent.change(screen.getByTestId("inp-query"), { target: { value: "Acme" } });

    expect(screen.getByTestId("kpi-total").textContent).toContain("3");
    expect(screen.getByTestId("kpi-won").textContent).toContain("1");
    expect(screen.getAllByTestId("lead-row")).toHaveLength(1);
  });
});
