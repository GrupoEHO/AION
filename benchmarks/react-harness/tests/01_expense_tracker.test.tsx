import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import ExpenseTracker from "../src/01_expense_tracker";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("01_expense_tracker", () => {
  it("adds expenses and computes total and food subtotal", () => {
    render(<ExpenseTracker />);
    fireEvent.change(screen.getByTestId("inp-title"), { target: { value: "Tacos" } });
    fireEvent.change(screen.getByTestId("inp-amount"), { target: { value: "120.5" } });
    fireEvent.change(screen.getByTestId("sel-cat"), { target: { value: "food" } });
    fireEvent.click(screen.getByTestId("btn-add"));

    fireEvent.change(screen.getByTestId("inp-title"), { target: { value: "Metro" } });
    fireEvent.change(screen.getByTestId("inp-amount"), { target: { value: "30" } });
    fireEvent.change(screen.getByTestId("sel-cat"), { target: { value: "transport" } });
    fireEvent.click(screen.getByTestId("btn-add"));

    expect(screen.getByTestId("hdr").textContent).toContain("2");
    expect(screen.getByTestId("total").textContent).toContain("150.50");
    expect(screen.getByTestId("food-total").textContent).toContain("120.50");
  });
});
