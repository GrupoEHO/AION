// Auto-generated from benchmarks/v2/tasks/04_remote_api_dashboard/contract.json — do not edit by hand.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import RemoteApiDashboard from "../src/04_remote_api_dashboard";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("04_remote_api_dashboard", () => {
  it("satisfies neutral v2 contract", () => {
    render(<RemoteApiDashboard />);
    fireEvent.change(screen.getByTestId("token_input"), { target: { value: "secret-jwt" } });
    fireEvent.change(screen.getByTestId("region_select"), { target: { value: "us" } });

    expect((screen.getByTestId("region_select") as HTMLInputElement | HTMLSelectElement).value).toBe("us");
    expect((screen.getByTestId("refresh_button") as HTMLButtonElement | HTMLInputElement).disabled).toBe(false);
    expect(screen.queryByTestId("loading_indicator")).toBeNull();
    const stored = Object.keys(localStorage).map((k) => localStorage.getItem(k) || "").join(" ");
    expect(stored).not.toContain("secret-jwt");
  });
});
