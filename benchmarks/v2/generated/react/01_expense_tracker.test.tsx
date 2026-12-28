// Auto-generated from benchmarks/v2/tasks/01_expense_tracker/contract.json — do not edit by hand.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import ExpenseTracker from "../src/01_expense_tracker";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("01_expense_tracker", () => {
  it("satisfies neutral v2 contract", () => {
    render(<ExpenseTracker />);
    fireEvent.change(screen.getByTestId("title_input"), { target: { value: "Tacos" } });
    fireEvent.change(screen.getByTestId("amount_input"), { target: { value: "120.5" } });
    fireEvent.change(screen.getByTestId("category_select"), { target: { value: "food" } });
    fireEvent.click(screen.getByTestId("add_button"));
    fireEvent.change(screen.getByTestId("title_input"), { target: { value: "Metro" } });
    fireEvent.change(screen.getByTestId("amount_input"), { target: { value: "30" } });
    fireEvent.change(screen.getByTestId("category_select"), { target: { value: "transport" } });
    fireEvent.click(screen.getByTestId("add_button"));

    expect(screen.getByTestId("count_label").textContent ?? "").toContain("2");
    expect(screen.getByTestId("total_label").textContent ?? "").toContain("150.50");
    expect(screen.getByTestId("food_total_label").textContent ?? "").toContain("120.50");
    expect(screen.getAllByTestId("expense_row")).toHaveLength(2);
    expect((screen.getByTestId("title_input") as HTMLInputElement | HTMLSelectElement).value).toBe("");
  });
});
