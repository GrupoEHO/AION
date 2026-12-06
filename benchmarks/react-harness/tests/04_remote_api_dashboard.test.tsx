import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import RemoteApiDashboard from "../src/04_remote_api_dashboard";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("04_remote_api_dashboard", () => {
  it("tracks bearer token in memory only and persists selected region", () => {
    render(<RemoteApiDashboard />);
    fireEvent.change(screen.getByTestId("inp-tok"), { target: { value: "secret-jwt" } });
    fireEvent.change(screen.getByTestId("sel-reg"), { target: { value: "us" } });

    expect((screen.getByTestId("sel-reg") as HTMLSelectElement).value).toBe("us");
    expect((screen.getByTestId("btn-sync") as HTMLButtonElement).disabled).toBe(false);
    // Token must never be persisted in localStorage
    const allStored = Object.keys(localStorage).map((k) => localStorage.getItem(k) || "").join(" ");
    expect(allStored).not.toContain("secret-jwt");
  });
});
