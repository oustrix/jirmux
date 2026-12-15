import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import UpdateButton from "./UpdateButton";

afterEach(cleanup);

describe("UpdateButton", () => {
  it("shows an error marker with the message and retries via check", () => {
    const check = vi.fn();
    const updater = {
      version: "0.1.0",
      state: { kind: "error", message: "сеть недоступна" },
      check,
      install: vi.fn(),
      restart: vi.fn(),
    } as unknown as Parameters<typeof UpdateButton>[0]["updater"];
    const { container } = render(<UpdateButton updater={updater} />);
    const dot = container.querySelector(".dot.error");
    expect(dot).not.toBeNull();
    expect(dot?.getAttribute("title")).toBe("сеть недоступна");
    fireEvent.click(screen.getByRole("button", { name: "Повторить" }));
    expect(check).toHaveBeenCalledTimes(1);
  });
});
