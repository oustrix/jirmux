import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { IssueDetails } from "../api";

const api = vi.hoisted(() => ({ openUrl: vi.fn() }));
vi.mock("../api", () => api);

import DescriptionTab from "./DescriptionTab";

const details = (description_html: string | null): IssueDetails => ({
  key: "A-1",
  summary: "s",
  status: "Open",
  status_category: "new",
  issue_type: "Task",
  priority: null,
  assignee: null,
  reporter: null,
  story_points: null,
  epic: null,
  labels: [],
  components: [],
  created: null,
  updated: null,
  due_date: null,
  description_html,
});

beforeEach(() => {
  api.openUrl.mockReset();
  api.openUrl.mockResolvedValue(undefined);
});
afterEach(cleanup);

describe("DescriptionTab", () => {
  it("shows loading", () => {
    render(<DescriptionTab details={null} error={null} onRetry={vi.fn()} />);
    expect(screen.getByText("Loading…")).toBeTruthy();
  });

  it("shows placeholder when description is empty", () => {
    render(
      <DescriptionTab details={details(null)} error={null} onRetry={vi.fn()} />,
    );
    expect(screen.getByText("No description")).toBeTruthy();
  });

  it("shows error with retry when details fail", () => {
    const onRetry = vi.fn();
    render(
      <DescriptionTab
        details={null}
        error={{ code: "error", message: "Jira: HTTP 500" }}
        onRetry={onRetry}
      />,
    );
    expect(screen.getByText("Jira: HTTP 500")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("keeps the last description when a refresh fails", () => {
    render(
      <DescriptionTab
        details={details("<p>still here</p>")}
        error={{ code: "error", message: "Jira: HTTP 500" }}
        onRetry={vi.fn()}
      />,
    );
    expect(screen.getByText("still here")).toBeTruthy();
  });

  it("renders description html", () => {
    render(
      <DescriptionTab
        details={details(
          '<h2>Context</h2><table class="confluenceTable"><tbody><tr><td>a</td></tr></tbody></table>',
        )}
        error={null}
        onRetry={vi.fn()}
      />,
    );
    expect(screen.getByRole("heading", { name: "Context" })).toBeTruthy();
    expect(screen.getByRole("cell", { name: "a" })).toBeTruthy();
  });

  it("replaces images without src with a placeholder", () => {
    const { container } = render(
      <DescriptionTab
        details={details('<img alt="x"><img src="data:image/png;base64,AA">')}
        error={null}
        onRetry={vi.fn()}
      />,
    );
    expect(screen.getAllByText("Image — open in Jira")).toHaveLength(1);
    expect(container.querySelectorAll("img")).toHaveLength(1);
  });

  it("opens links externally", async () => {
    render(
      <DescriptionTab
        details={details(
          '<a href="https://e.com/x">ext</a><a href="#a">anchor</a>',
        )}
        error={null}
        onRetry={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByText("ext"));
    await waitFor(() =>
      expect(api.openUrl).toHaveBeenCalledWith("https://e.com/x"),
    );
    fireEvent.click(screen.getByText("anchor"));
    expect(api.openUrl).toHaveBeenCalledTimes(1);
  });

  it("shows an error when a link cannot be opened", async () => {
    api.openUrl.mockRejectedValue({ code: "error", message: "no browser" });
    render(
      <DescriptionTab
        details={details('<a href="https://e.com/x">ext</a>')}
        error={null}
        onRetry={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByText("ext"));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "no browser",
    );
  });
});
