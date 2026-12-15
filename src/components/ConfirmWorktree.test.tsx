import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorktreePlan } from "../api";
import ConfirmWorktree from "./ConfirmWorktree";

afterEach(cleanup);

const show = (plan: WorktreePlan, busy = false) => {
  const onConfirm = vi.fn();
  const onClose = vi.fn();
  render(
    <ConfirmWorktree
      plan={plan}
      busy={busy}
      onConfirm={onConfirm}
      onClose={onClose}
    />,
  );
  return { onConfirm, onClose };
};

const button = (name: string) =>
  screen.getByRole("button", { name }) as HTMLButtonElement;

describe("ConfirmWorktree", () => {
  it("shows a conflict without a way to confirm", () => {
    const { onClose } = show({ kind: "Conflict", reason: "Folder is taken" });
    expect(screen.getByText("Folder is taken")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /start/i })).toBeNull();
    fireEvent.click(button("Close"));
    expect(onClose).toHaveBeenCalled();
  });

  it("reuses an existing worktree without a base", () => {
    const { onConfirm } = show({ kind: "Reuse", path: "/wt/A-1/repo" });
    expect(screen.getByText("/wt/A-1/repo")).toBeTruthy();
    fireEvent.click(button("Start"));
    expect(onConfirm).toHaveBeenCalledWith(null);
  });

  it("requires a base branch when the backend could not pick one", () => {
    const { onConfirm } = show({
      kind: "AddNewBranch",
      path: "/wt/A-1/repo",
      branch: "A-1",
      base: null,
      local_branches: ["main", "develop"],
    });
    const go = button("Create and start");
    expect(go.disabled).toBe(true);

    fireEvent.change(screen.getByRole("combobox"), {
      target: { value: "develop" },
    });
    expect(go.disabled).toBe(false);
    fireEvent.click(go);
    expect(onConfirm).toHaveBeenCalledWith("develop");
  });

  it("uses the planned base without asking", () => {
    const { onConfirm } = show({
      kind: "AddNewBranch",
      path: "/wt/A-1/repo",
      branch: "A-1",
      base: "main",
      local_branches: ["main"],
    });
    expect(screen.queryByRole("combobox")).toBeNull();
    fireEvent.click(button("Create and start"));
    expect(onConfirm).toHaveBeenCalledWith(null);
  });

  it("disables both actions while busy", () => {
    show(
      { kind: "AddExistingBranch", path: "/wt/A-1/repo", branch: "A-1" },
      true,
    );
    expect(button("Create and start").disabled).toBe(true);
    expect(button("Cancel").disabled).toBe(true);
  });
});
