// @vitest-environment jsdom
// Regression tests (red -> green) for GOAT 1 parity on remote new-thread onboarding/hero,
// workspace/worktree toolbar, and project-aware machine switching.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, ServerProviderEntry } from "@goat2/contracts-rs";
import { ProjectId } from "@goat2/contracts";
import { scopeProjectRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { NewThreadHero, useNewThreadTarget } from "./NewThreadHero";
import { NewThreadToolbar } from "./NewThreadToolbar";
import {
  __resetNewThreadDraftForTests,
  chooseNewThreadEnvMode,
  GOAT2_SCRATCH_PROJECT_ID,
  newThreadProject,
  readNewThreadDraft,
  setGoat2HostProjects,
  setRemoteNewThreadOptions,
  targetNewThread,
  targetNewThreadMachine,
} from "./newThreadDraft";

const AT = "2026-12-05T00:00:00.000Z";
const makeProject = (id: string, title: string, workspaceRoot: string): Project => ({
  id,
  title,
  workspaceRoot,
  defaultModelSelection: null,
  scripts: [],
  createdAt: AT,
  updatedAt: AT,
  deletedAt: null,
});
const providers = [{ instanceId: "codex" }] as ServerProviderEntry[];

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  localStorage.clear();
  __resetNewThreadDraftForTests();
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn(() => ({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => true,
    })),
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  localStorage.clear();
  __resetNewThreadDraftForTests();
  vi.restoreAllMocks();
});

describe("remote new-thread GOAT 1 parity", () => {
  it("renders v1 DraftHeroHeadline (not raw Run on text or native Project select) when targeting another machine", async () => {
    setGoat2HostProjects([makeProject("local-goat", "goat2", "/Users/jun/Developer/goat2")]);
    targetNewThread(scopeProjectRef(GOAT2_ENVIRONMENT_ID, ProjectId.make("local-goat")));
    targetNewThreadMachine({ nodeId: "mac-studio", name: "mac-studio" });
    setRemoteNewThreadOptions(
      { nodeId: "mac-studio", name: "mac-studio" },
      [makeProject("studio-api", "remote-api", "/Users/jun/Developer/remote-api")],
      providers,
      ["studio-api"],
    );

    await act(async () => root.render(<NewThreadHero />));

    // Must render GOAT 1's styled DraftHeroHeadline instead of raw "Run on mac-studio" + native <select>.
    expect(container.querySelector('select[aria-label="Project"]')).toBeNull();
    expect(container.textContent).not.toContain("Run on mac-studio");
    expect(container.querySelector("h1")?.textContent).toContain("What should we work on?");
    const trigger = container.querySelector<HTMLElement>("[data-draft-project-trigger]");
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain("No project");
  });

  it("keeps the remote machine when picking a remote project or switching to No project through DraftHeroHeadline", async () => {
    const remoteRepo = makeProject("studio-goat", "goat2", "/Users/jun/Developer/goat2");
    const remoteApi = makeProject("studio-api", "remote-api", "/Users/jun/Developer/remote-api");
    setGoat2HostProjects([makeProject("local-goat", "goat2", "/Users/jun/Developer/goat2")]);
    targetNewThread(scopeProjectRef(GOAT2_ENVIRONMENT_ID, ProjectId.make("local-goat")));
    targetNewThreadMachine({ nodeId: "mac-studio", name: "mac-studio" });
    setRemoteNewThreadOptions({ nodeId: "mac-studio", name: "mac-studio" }, [remoteRepo, remoteApi], providers, ["studio-goat", "studio-api"]);

    let target: ReturnType<typeof useNewThreadTarget> | null = null;
    function Probe() {
      target = useNewThreadTarget();
      return null;
    }

    await act(async () => root.render(<><NewThreadHero /><Probe /></>));

    // Carried project renders inside GOAT 1's DraftHeroProjectHeading with "or start without a project".
    expect(container.querySelector('select[aria-label="Project"]')).toBeNull();
    expect(container.querySelector("[data-draft-project-trigger]")?.textContent).toContain("goat2");
    expect(container.textContent).toContain("or start without a project");
    expect(target).toMatchObject({
      machine: { nodeId: "mac-studio", name: "mac-studio" },
      projectId: "studio-goat",
      cwd: "/Users/jun/Developer/goat2",
    });

    // Clicking "or start without a project" switches to No project while staying on mac-studio.
    const noProjectBtn = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("or start without a project"),
    );
    expect(noProjectBtn).toBeDefined();
    await act(async () => {
      noProjectBtn!.click();
    });
    expect(readNewThreadDraft().machine).toEqual({ nodeId: "mac-studio", name: "mac-studio" });
    expect(newThreadProject().id).toBe(GOAT2_SCRATCH_PROJECT_ID);
    expect(container.querySelector("h1")?.textContent).toContain("What should we work on?");
  });

  it("renders v1 BranchToolbarEnvModeSelector (not native Workspace select) for remote git projects and hides it for non-git projects", async () => {
    const remoteGit = makeProject("studio-git", "goat2", "/Users/jun/Developer/goat2");
    const remotePlain = makeProject("studio-plain", "notes", "/Users/jun/notes");
    targetNewThreadMachine({ nodeId: "mac-studio", name: "mac-studio" });
    setRemoteNewThreadOptions({ nodeId: "mac-studio", name: "mac-studio" }, [remoteGit, remotePlain], providers, ["studio-git"]);
    targetNewThread(scopeProjectRef("mac-studio" as never, ProjectId.make("studio-git")));

    await act(async () => root.render(<NewThreadToolbar />));

    // Styled v1 Workspace control button, never a raw HTML <select>.
    expect(container.querySelector('select[aria-label="Workspace"]')).toBeNull();
    const workspaceButton = container.querySelector<HTMLButtonElement>('button[aria-label="Workspace"]');
    expect(workspaceButton).not.toBeNull();
    expect(workspaceButton?.textContent).toContain("Local");

    // Switching to worktree mode shows the styled control as New worktree.
    await act(async () => chooseNewThreadEnvMode("worktree"));
    expect(workspaceButton?.textContent).toContain("New worktree");

    // Non-git remote project offers no workspace mode control (matching GOAT 1 offersWorkspaceModes).
    await act(async () => targetNewThread(scopeProjectRef("mac-studio" as never, ProjectId.make("studio-plain"))));
    expect(container.querySelector('button[aria-label="Workspace"]')).toBeNull();
    expect(container.querySelector('select[aria-label="Workspace"]')).toBeNull();
  });

  it("keeps remote-scoped scratch when remote options are cleared after a remote project was chosen", async () => {
    const remoteGit = makeProject("studio-git", "goat2", "/Users/jun/Developer/goat2");
    targetNewThreadMachine({ nodeId: "mac-studio", name: "mac-studio" });
    setRemoteNewThreadOptions({ nodeId: "mac-studio", name: "mac-studio" }, [remoteGit], providers, ["studio-git"]);
    targetNewThread(scopeProjectRef("mac-studio" as never, ProjectId.make("studio-git")));
    // Simulate a reload/disconnect clearing remote options while projectId still names studio-git.
    setRemoteNewThreadOptions({ nodeId: "mac-studio", name: "mac-studio" }, [], providers, []);

    expect(newThreadProject()).toMatchObject({ id: GOAT2_SCRATCH_PROJECT_ID, environmentId: "mac-studio" });
    await act(async () => root.render(<NewThreadHero />));
    expect(container.querySelector("h1")?.textContent).toContain("What should we work on?");
    expect(container.querySelector("[data-draft-project-trigger]")?.textContent).toContain("No project");
  });
});
