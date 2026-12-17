import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import UpdateButton from "./UpdateButton";

afterEach(cleanup);

describe("UpdateButton", () => {
  it("shows an error marker with the message and retries via check", () => {
    const check = vi.fn();
    const updater = {
      version: "0.1.0",
      state: { kind: "error", message: "network unreachable" },
      check,
      install: vi.fn(),
      restart: vi.fn(),
    } as unknown as Parameters<typeof UpdateButton>[0]["updater"];
    const { container } = render(<UpdateButton updater={updater} />);
    expect(container.querySelector(".dot.error")).not.toBeNull();
    expect(screen.getByRole("tooltip").textContent).toBe("network unreachable");
    expect(container.querySelector(".version")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(check).toHaveBeenCalledTimes(1);
  });
});
