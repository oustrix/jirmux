import { beforeEach, expect, it, vi } from "vitest";

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: tauri.listen }));

import * as api from "./api";
import { onOpenChat } from "./api";

const chat = { id: "c1", issue: { key: "A-1" } };
let click: () => void;

beforeEach(() => {
  tauri.invoke.mockReset().mockResolvedValue(null);
  tauri.listen.mockReset().mockImplementation(async (_name, cb) => {
    click = cb;
    return () => {};
  });
});

it("tells the click that started jirmux", async () => {
  tauri.invoke.mockResolvedValueOnce(chat);
  const opened = vi.fn();
  await onOpenChat(opened);
  await vi.waitFor(() => expect(opened).toHaveBeenCalledWith(chat));
  expect(opened).toHaveBeenCalledTimes(1);
});

it("tells later clicks, and nothing without one", async () => {
  const opened = vi.fn();
  await onOpenChat(opened);
  await vi.waitFor(() => expect(tauri.invoke).toHaveBeenCalledTimes(1));
  expect(opened).not.toHaveBeenCalled();
  tauri.invoke.mockResolvedValueOnce(chat);
  click();
  await vi.waitFor(() => expect(opened).toHaveBeenCalledWith(chat));
});

it("calls the commands of the pipeline with the names they take", async () => {
  const issue = { key: "A-1" } as api.Issue;
  const agent = { id: "helper" } as api.Agent;
  const choices: api.PlaceChoice[] = [
    { repo: "api", plan: null, base: null, dir: "api", branch: "A-1" },
  ];
  const picks = [{ decision: 1, option: 2 }];
  const settings = {
    auto: false,
    tasks: 1,
    architects: 3,
    reviews: 1,
    review_tokens: 15,
  };
  const key = "A-1";
  const calls: [() => Promise<unknown>, string, object?][] = [
    [() => api.getPipeline(key), "get_pipeline", { key }],
    [() => api.pipelines(), "pipelines"],
    [() => api.startOver(issue), "start_over", { issue }],
    [
      () => api.approveSolution(key, 2, choices, picks),
      "approve_solution",
      { key, version: 2, choices, picks },
    ],
    [() => api.getInbox(), "inbox"],
    [
      () => api.handOver(issue, true),
      "hand_over",
      { issue, replaceBroken: true },
    ],
    [
      () => api.changeDecision(key, 2, 1, 3),
      "change_decision",
      { key, version: 2, decision: 1, option: 3 },
    ],
    [() => api.fileReady(key), "file_ready", { key }],
    [
      () => api.sendBackSolution(key, "no"),
      "send_back_solution",
      { key, comment: "no" },
    ],
    [() => api.dropOffer(key), "drop_offer", { key }],
    [
      () => api.addPipelineRepos(key, "code", choices),
      "add_pipeline_repos",
      { key, step: "code", choices },
    ],
    [
      () => api.refusePipelineRepos(key, "code", "no"),
      "refuse_pipeline_repos",
      { key, step: "code", comment: "no" },
    ],
    [() => api.pausePipeline(key), "pause_pipeline", { key }],
    [() => api.continuePipeline(key), "continue_pipeline", { key }],
    [() => api.stopPipeline(key), "stop_pipeline", { key }],
    [() => api.retryStep(key, "code"), "retry_step", { key, step: "code" }],
    [() => api.listAgents(), "list_agents"],
    [() => api.saveAgent(agent, agent), "save_agent", { agent, was: agent }],
    [() => api.createAgent("Helper"), "create_agent", { name: "Helper" }],
    [() => api.resetAgent("helper"), "reset_agent", { id: "helper" }],
    [() => api.deleteAgent("helper"), "delete_agent", { id: "helper" }],
    [() => api.listSkills(), "list_skills"],
    [() => api.agentFixedText(agent), "agent_fixed_text", { agent }],
    [
      () => api.setPipelineSettings(settings),
      "set_pipeline_settings",
      { settings },
    ],
    [() => api.pipelineScheme("dev"), "pipeline_scheme", { kind: "dev" }],
    [
      () => api.acceptResearch("K-1", 2),
      "accept_research",
      { key: "K-1", version: 2 },
    ],
  ];
  for (const [run, name, args] of calls) {
    await run();
    expect(tauri.invoke).toHaveBeenLastCalledWith(name, args);
  }
});

it("tells whose pipeline changed", async () => {
  const changed = vi.fn();
  await api.onPipelineChanged(changed);
  const [name, cb] = tauri.listen.mock.calls[0];
  expect(name).toBe("pipeline-changed");
  cb({ payload: "A-1" });
  expect(changed).toHaveBeenCalledWith("A-1");
});
