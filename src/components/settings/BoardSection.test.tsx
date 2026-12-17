import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../../bindings/Settings";

const api = vi.hoisted(() => ({ setStatusOrder: vi.fn() }));
vi.mock("../../api", () => api);

import BoardSection, { move } from "./BoardSection";

const settings = {
  status_order: ["a", "b", "c"],
  default_status_order: ["x", "y"],
} as unknown as Settings;

function renderSection(onChanged = vi.fn()) {
  render(
    <BoardSection
      settings={settings}
      onChanged={onChanged}
      highlight={new Set()}
    />,
  );
  return onChanged;
}

beforeEach(() => api.setStatusOrder.mockResolvedValue(undefined));
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("move", () => {
  it("moves an item", () => {
    expect(move(["a", "b", "c"], 0, 2)).toEqual(["b", "c", "a"]);
  });
  it("keeps the list for the same index", () => {
    expect(move(["a", "b", "c"], 1, 1)).toEqual(["a", "b", "c"]);
  });
});

describe("BoardSection", () => {
  it("adds a status on Enter and ignores blanks and duplicates", () => {
    const onChanged = renderSection();
    const input = screen.getByLabelText("Add status");
    fireEvent.change(input, { target: { value: "  " } });
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.change(input, { target: { value: "A" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(api.setStatusOrder).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: "qa" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(api.setStatusOrder).toHaveBeenCalledWith(["a", "b", "c", "qa"]);
    expect(onChanged).not.toHaveBeenCalled();
  });

  it("removes a status", () => {
    renderSection();
    fireEvent.click(screen.getByLabelText("Remove b"));
    expect(api.setStatusOrder).toHaveBeenCalledWith(["a", "c"]);
  });

  it("resets to the default order", () => {
    renderSection();
    fireEvent.click(screen.getByText("Reset to default"));
    expect(api.setStatusOrder).toHaveBeenCalledWith(["x", "y"]);
  });

  it("reorders by drag and drop", () => {
    renderSection();
    const rows = screen.getAllByRole("listitem");
    fireEvent.dragStart(rows[0]);
    fireEvent.dragOver(rows[2]);
    fireEvent.drop(rows[2]);
    expect(api.setStatusOrder).toHaveBeenCalledWith(["b", "c", "a"]);
  });

  it("reorders with Alt+ArrowDown and Alt+ArrowUp", async () => {
    renderSection();
    const rows = screen.getAllByRole("listitem");
    fireEvent.keyDown(rows[0], { key: "ArrowDown", altKey: true });
    expect(api.setStatusOrder).toHaveBeenLastCalledWith(["b", "a", "c"]);
    const after = screen.getAllByRole("listitem");
    expect(document.activeElement).toBe(after[1]);
    fireEvent.keyDown(after[2], { key: "ArrowUp", altKey: true });
    await waitFor(() =>
      expect(api.setStatusOrder).toHaveBeenLastCalledWith(["b", "c", "a"]),
    );
  });
});
