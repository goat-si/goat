// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, expect, it, vi } from "vitest";
import type { Project, ServerProviderEntry } from "@goat2/contracts-rs";
import { ProjectId } from "@goat2/contracts";
import { server_provider_entry__codex as provider } from "../../../packages/contracts-rs/test/fixtures.gen.ts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { NewThreadHero } from "./NewThreadHero";
import { NewThreadToolbar } from "./NewThreadToolbar";
import {
  __resetNewThreadDraftForTests,
  firstHealthyProviderSelection,
  LAST_USED_MODEL_STORAGE_KEY,
  readPersistedLastUsedModel,
  setGoat2HostProjects,
  targetNewThread,
  writePersistedLastUsedModel,
} from "./newThreadDraft";

vi.mock("./components/BranchToolbar", () => ({ BranchToolbar: () => <span>Workspace controls</span> }));
afterEach(() => {
  window.localStorage.clear();
  __resetNewThreadDraftForTests();
});

it("states when an active host project cannot be decoded", () => {
  setGoat2HostProjects([{ id: "invalid", title: "", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: "2026-11-01T00:00:00Z", updatedAt: "2026-11-01T00:00:00Z" } as unknown as Project]);
  expect(renderToStaticMarkup(<NewThreadToolbar />)).toContain("Project details unavailable");
});

it("states when the selected project is invalid even if another project is valid", () => {
  const base = { workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: "2026-11-01T00:00:00Z", updatedAt: "2026-11-01T00:00:00Z" };
  setGoat2HostProjects([{ ...base, id: "valid", title: "Valid" }, { ...base, id: "invalid", title: "" }] as unknown as Project[]);
  targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("invalid") });
  expect(renderToStaticMarkup(<NewThreadToolbar />)).toContain("Project details unavailable");
});

it("renders the GOAT bot face above NewThreadHero headline and compact sleek NewThreadToolbar", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(<NewThreadHero />);
  });
  expect(container.querySelector("[data-new-thread-face] [data-bot-face]")).not.toBeNull();
  expect(container.textContent).toContain("What do you need done?");
  act(() => {
    root.unmount();
  });
  container.remove();

  // With No project and a single machine, omit the empty hanging ContextStrip completely.
  expect(renderToStaticMarkup(<NewThreadToolbar />)).toBe("");

  // With a real project selected, render the compact sleek ContextStrip without -mt-4.
  setGoat2HostProjects([
    {
      id: "proj-1",
      title: "Demo",
      workspaceRoot: "/repo/demo",
      defaultModelSelection: null,
      scripts: [],
      createdAt: "2026-11-01T00:00:00Z",
      updatedAt: "2026-11-01T00:00:00Z",
    } as unknown as Project,
  ]);
  targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("proj-1") });
  const toolbarHtml = renderToStaticMarkup(<NewThreadToolbar />);
  expect(toolbarHtml).toContain("data-slot=\"composer-context-strip\"");
  expect(toolbarHtml).not.toContain("-mt-4");
});

it("NEW-CHAT-MODEL-01: persists last-used model + effort and falls back to first healthy provider", () => {
  expect(readPersistedLastUsedModel()).toBeNull();
  writePersistedLastUsedModel({
    instanceId: "claude",
    model: "claude-opus-4-6",
    options: [{ id: "reasoningEffort", value: "high" }],
  });
  expect(readPersistedLastUsedModel()).toEqual({
    instanceId: "claude",
    model: "claude-opus-4-6",
    options: [{ id: "reasoningEffort", value: "high" }],
  });
  expect(window.localStorage.getItem(LAST_USED_MODEL_STORAGE_KEY)).toContain("claude-opus-4-6");

  // Re-reading from localStorage after cache reset restores the exact selection + effort.
  __resetNewThreadDraftForTests();
  expect(readPersistedLastUsedModel()).toEqual({
    instanceId: "claude",
    model: "claude-opus-4-6",
    options: [{ id: "reasoningEffort", value: "high" }],
  });

  // Prefer a ready, signed-in provider over a usable warning, skipping disabled and empty entries.
  const model = (slug: string) => ({ slug, name: slug, isCustom: false, capabilities: null });
  const entries: ServerProviderEntry[] = [
    { ...provider, instanceId: "disabled-p", enabled: false },
    { ...provider, instanceId: "empty-p", probe: { ...provider.probe, models: [] } },
    { ...provider, instanceId: "warn-p", probe: { ...provider.probe, status: "warning", models: [model("m-warn")] } },
    { ...provider, instanceId: "logged-out-p", probe: { ...provider.probe, auth: { status: "unauthenticated" } } },
    { ...provider, instanceId: "ready-p", probe: { ...provider.probe, models: [model("m-ready")] } },
  ];
  expect(firstHealthyProviderSelection(entries)).toEqual({
    instanceId: "ready-p",
    model: "m-ready",
  });
});

it("keeps ordinary effort but strips persistence from both cached and previously stored defaults", () => {
  const model = { instanceId: "local", model: "sample" };
  const effort = { id: "reasoningEffort", value: "low" };
  for (const value of [true, false]) {
    writePersistedLastUsedModel({ ...model, options: [effort, { id: "persistenceMode", value }] });
    expect(readPersistedLastUsedModel()).toEqual({ ...model, options: [effort] });
    expect(JSON.parse(window.localStorage.getItem(LAST_USED_MODEL_STORAGE_KEY)!)).toEqual({ ...model, options: [effort] });
  }
  __resetNewThreadDraftForTests();
  window.localStorage.setItem(LAST_USED_MODEL_STORAGE_KEY, JSON.stringify({
    ...model, options: [{ id: "reasoningEffort", value: "persistent" }],
  }));
  expect(readPersistedLastUsedModel()?.options ?? []).toEqual([]);
});
