// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, ServerProviderEntry } from "@goat2/contracts-rs";
import { EnvironmentId, ProjectId } from "@goat2/contracts";
import { MACHINE_OPTIONS_RETRY_DELAYS_MS, MACHINE_OPTIONS_SLOW_MS, NewThreadMachinePicker } from "./NewThreadMachinePicker";
import { NewThreadHero, useNewThreadTarget } from "./NewThreadHero";
import { NewThreadToolbar } from "./NewThreadToolbar";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { updateProjectOnHost } from "./state/projects";
import { useHandleNewThread } from "./palette/useHandleNewThread";
import type { HostClient } from "./host/client";
import { setGoat2RefsClient } from "./state/vcs";
import { readGroupTarget } from "./sidebar/groupTargetMemory";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { __resetNewThreadDraftForTests, chooseNewThreadEnvMode, LAST_USED_PROJECT_STORAGE_KEY, listedProjects, newThreadCwd, newThreadProject, newThreadWorkspaceStrategy, readNewThreadDraft, setGoat2HostProjects, setNewThreadWorkspace, targetNewThread, targetNewThreadMachine } from "./newThreadDraft";

const command = vi.fn();
const listRefs = vi.fn();
const gitStatus = vi.fn();
const subscribe = vi.fn(() => () => {});
const client = { command, listRefs, gitStatus, subscribe, getSnapshot: () => ({ connection: "open" }) };
vi.mock("./host/HostProvider.tsx", () => ({ useClient: () => client, useOptionalHostClient: () => null, getActiveHostClient: () => null }));
const defaultFleetMachines = () => [
  { status: { machine: { nodeId: "local", name: "Local" }, state: "online", path: null }, cached: false, sample: undefined as unknown },
  { status: { machine: { nodeId: "remote", name: "Studio" }, state: "online", path: "direct" }, cached: false, sample: undefined as unknown },
  { status: { machine: { nodeId: "offline", name: "Offline" }, state: "offline", path: "direct" }, cached: true, sample: undefined as unknown },
];
let fleetMachines = defaultFleetMachines();
vi.mock("./fleet/useFleetFeed.ts", () => ({ useFleetFeed: () => ({ live: true, snapshot: { machines: fleetMachines } }) }));

const project = (id: string, root: string): Project => ({ id, title: id, workspaceRoot: root, defaultModelSelection: null, scripts: [], createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" } as unknown as Project);
const providers = [{ instanceId: "remote-provider" }] as ServerProviderEntry[];
const options = { projects: [{ ...project("git", "/remote/git"), defaultModelSelection: { instanceId: "remote-provider", model: "remote-model", options: [{ id: "effort", value: "high" }] } }, project("plain", "/remote/plain")], providers, worktreeProjectIds: ["git"] };
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  });
  localStorage.clear();
  fleetMachines = defaultFleetMachines();
  __resetNewThreadDraftForTests();
  command.mockReset();
  listRefs.mockReset();
  gitStatus.mockReset();
  listRefs.mockResolvedValue({ ok: false, error: { code: "not_available", reason: "not_available", message: "No refs", retryable: false } });
  setGoat2RefsClient(null);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); setGoat2RefsClient(null); __resetNewThreadDraftForTests(); setWebLocaleForTest(null); });

describe("remote new-thread machine options", () => {
  it("loads the picked machine's options and retries a failed options request inline", async () => {
    command.mockResolvedValueOnce({ ok: false, error: { message: "Studio unavailable" } }).mockResolvedValueOnce({ ok: true, value: { machineNewThreadOptions: options } });
    setGoat2HostProjects([{ ...project("local", "/local"), defaultThreadEnvMode: "worktree" }]);
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("local") });
    await act(async () => root.render(<NewThreadMachinePicker />));
    expect(container.querySelector('button[aria-label="Run on"]')?.textContent).toBe("This machine");
    await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
    expect(container.textContent).toContain("Studio unavailable");
    expect(readNewThreadDraft().hostProjects).toEqual([]);
    await act(async () => Array.from(container.querySelectorAll("button")).find((b) => b.textContent === "Retry")!.click());
    expect(command).toHaveBeenCalledTimes(2);
    expect(command).toHaveBeenLastCalledWith({ type: "get_machine_new_thread_options", machine: { nodeId: "remote", name: "Studio" } });
    expect(readNewThreadDraft().remoteProviders).toEqual(providers);
    expect(listedProjects().map((p) => p.id)).toEqual(["local", "goat2-no-project"]);
    const update = vi.fn().mockResolvedValue({ ok: true, value: { project: { ...project("local", "/local"), title: "Updated local", defaultThreadEnvMode: "worktree" } } });
    await act(async () => { await updateProjectOnHost({ getSnapshot: () => ({ connection: "open" }), command: update } as unknown as Pick<HostClient, "command" | "getSnapshot">, { projectId: "local", title: "Updated local" }); });
    expect(update).toHaveBeenCalledWith({ type: "update_project", projectId: "local", title: "Updated local" });
    expect(listedProjects().map((p) => p.title)).toEqual(["Updated local", "No project"]);
    expect(readNewThreadDraft().hostProjects.map((p) => p.id)).toEqual(["git", "plain"]);
    let target: ReturnType<typeof useNewThreadTarget> | undefined;
    let palette: ReturnType<typeof useHandleNewThread> | undefined;
    function Probe() { target = useNewThreadTarget(); palette = useHandleNewThread(); return null; }
    await act(async () => root.render(<><NewThreadHero /><Probe /></>));
    expect(container.querySelector('select[aria-label="Project"]')).toBeNull();
    act(() => targetNewThread({ environmentId: EnvironmentId.make("remote"), projectId: ProjectId.make("git") }));
    act(() => chooseNewThreadEnvMode("worktree"));
    await act(async () => root.render(<><NewThreadHero /><NewThreadToolbar /><Probe /></>));
    expect(container.querySelector('button[aria-label="Workspace"]')?.textContent).toContain("New worktree");
    expect(target).toMatchObject({ machine: { nodeId: "remote" }, projectId: "git", cwd: "/remote/git", modelSelection: { instanceId: "remote-provider", model: "remote-model", options: [{ id: "effort", value: "high" }] }, workspaceStrategy: { type: "worktree", baseRef: "HEAD", startFromOrigin: true } });
    expect(container.textContent).toContain("From current branch");
    expect(container.textContent).not.toContain("From current branch (remote)");
    act(() => setWebLocaleForTest("ko"));
    expect(container.textContent).toContain("현재 브랜치에서");
    await act(async () => root.render(<><NewThreadHero /><Probe /></>));
    expect(palette).toMatchObject({ activeDraftThread: null, defaultProjectRef: { environmentId: GOAT2_ENVIRONMENT_ID, projectId: "local" } });
    expect(newThreadCwd()).toBe("/remote/git");
    expect(newThreadWorkspaceStrategy()).toEqual({ type: "worktree", baseRef: "HEAD", startFromOrigin: true });
    expect(readNewThreadDraft().machine?.nodeId).toBe("remote");
    expect(localStorage.getItem(LAST_USED_PROJECT_STORAGE_KEY)).toBe(JSON.stringify("local"));
    act(() => targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("plain") }, null, true));
    act(() => chooseNewThreadEnvMode("worktree"));
    expect(newThreadWorkspaceStrategy()).toBeUndefined();
    act(() => targetNewThreadMachine(null));
    expect(newThreadProject().workspaceRoot).toBe("/local");
    expect(newThreadWorkspaceStrategy()).toEqual({ type: "worktree", baseRef: "HEAD", startFromOrigin: true });
  });

  it("ignores a late response after switching back to this machine", async () => {
    let resolve!: (value: unknown) => void;
    command.mockReturnValue(new Promise((r) => { resolve = r; }));
    setGoat2HostProjects([project("local", "/local")]);
    await act(async () => root.render(<NewThreadMachinePicker />));
    await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
    await act(async () => targetNewThreadMachine(null));
    await act(async () => resolve({ ok: true, value: { machineNewThreadOptions: options } }));
    expect(newThreadProject().workspaceRoot).toBe("/local");
    expect(readNewThreadDraft().remoteProviders).toBeNull();
  });

  it("invalidates an earlier catalog before a reload that fails", async () => {
    command.mockResolvedValueOnce({ ok: true, value: { machineNewThreadOptions: options } }).mockResolvedValueOnce({ ok: false, error: { message: "Disconnected" } });
    await act(async () => root.render(<NewThreadMachinePicker />));
    await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
    expect(readNewThreadDraft().remoteProviders).toEqual(providers);
    await act(async () => root.render(null));
    await act(async () => root.render(<NewThreadMachinePicker />));
    expect(container.textContent).toContain("Disconnected");
    expect(readNewThreadDraft().remoteProviders).toBeNull();
    expect(readNewThreadDraft().hostProjects).toEqual([]);
    expect(readNewThreadDraft().worktreeProjectIds).toEqual([]);
  });

  it("loads remote branches through list_refs with machine, defaults per v1, and keeps shown equal to sent", async () => {
    command.mockResolvedValue({ ok: true, value: { machineNewThreadOptions: options } });
    listRefs.mockResolvedValue({
      ok: true,
      value: {
        refs: [
          { name: "feature/remote", current: true, isDefault: false, isRemote: false, worktreePath: null },
          { name: "main", current: false, isDefault: true, isRemote: false, worktreePath: null },
          { name: "origin/release", current: false, isDefault: false, isRemote: true, remoteName: "origin", worktreePath: null },
        ],
        isRepo: true,
        hasPrimaryRemote: true,
        nextCursor: null,
        totalCount: 3,
      },
    });
    setGoat2RefsClient(client as unknown as HostClient);
    setGoat2HostProjects([project("local", "/local")]);
    await act(async () => root.render(<NewThreadMachinePicker />));
    // Picking Studio in the Run on list (NewThreadMachinePicker.browser.test.tsx drives the list itself).
    await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
    let target: ReturnType<typeof useNewThreadTarget> | undefined;
    function Probe() { target = useNewThreadTarget(); return null; }
    await act(async () => root.render(<><NewThreadHero /><NewThreadToolbar /><Probe /></>));
    await act(async () => targetNewThread({ environmentId: EnvironmentId.make("remote"), projectId: ProjectId.make("git") }));
    await act(async () => {
      chooseNewThreadEnvMode("worktree");
    });
    await vi.waitFor(() => {
      expect(container.querySelector<HTMLElement>('[data-new-thread-toolbar] [role="combobox"]')?.getAttribute("aria-label")).toBe("Branch: From main (remote)");
    });

    // list_refs went out with the remote machine and remote project cwd; no local git_status ran.
    expect(listRefs).toHaveBeenCalledWith(expect.objectContaining({
      cwd: "/remote/git",
      machine: { nodeId: "remote", name: "Studio" },
    }));
    expect(gitStatus).not.toHaveBeenCalled();

    // v1 resolveDefaultWorktreeBaseBranch prefers isDefault ("main") over current ("feature/remote").
    const combobox = container.querySelector<HTMLElement>('[data-new-thread-toolbar] [role="combobox"]');
    expect(combobox?.getAttribute("aria-label")).toBe("Branch: From main (remote)");
    expect(target?.workspaceStrategy).toEqual({ type: "worktree", baseRef: "main", startFromOrigin: true });
    expect(newThreadWorkspaceStrategy()).toEqual({ type: "worktree", baseRef: "main", startFromOrigin: true });

    // Turning startFromOrigin off updates both the displayed label and sent workspaceStrategy.
    await act(async () => setNewThreadWorkspace({ startFromOrigin: false }));
    expect(combobox?.getAttribute("aria-label")).toBe("Branch: From main");
    expect(target?.workspaceStrategy).toEqual({ type: "worktree", baseRef: "main", startFromOrigin: false });

    // Picking a remote-tracking ref displays "From origin/release" (no duplicate "(remote)") even with startFromOrigin on.
    await act(async () => setNewThreadWorkspace({ branch: "origin/release", startFromOrigin: true }));
    expect(combobox?.getAttribute("aria-label")).toBe("Branch: From origin/release");
    expect(target?.workspaceStrategy).toEqual({ type: "worktree", baseRef: "origin/release", startFromOrigin: true });

    // Switching back to Current workspace clears branch so no stale root branch is sent.
    await act(async () => chooseNewThreadEnvMode("local"));
    expect(readNewThreadDraft().workspace.branch).toBeNull();
    expect(newThreadWorkspaceStrategy()).toBeUndefined();
    expect(target?.workspaceStrategy).toBeUndefined();
  });

  it("falls back to From current branch and sends HEAD when remote list_refs fails (e.g. older peer)", async () => {
    command.mockResolvedValue({ ok: true, value: { machineNewThreadOptions: options } });
    listRefs.mockResolvedValue({
      ok: false,
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "Studio runs an older GOAT 2 that cannot list branches for remote worktrees; update it from Fleet",
        retryable: false,
      },
    });
    setGoat2RefsClient(client as unknown as HostClient);
    await act(async () => root.render(<NewThreadMachinePicker />));
    // Picking Studio in the Run on list (NewThreadMachinePicker.browser.test.tsx drives the list itself).
    await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
    let target: ReturnType<typeof useNewThreadTarget> | undefined;
    function Probe() { target = useNewThreadTarget(); return null; }
    await act(async () => root.render(<><NewThreadHero /><NewThreadToolbar /><Probe /></>));
    await act(async () => targetNewThread({ environmentId: EnvironmentId.make("remote"), projectId: ProjectId.make("git") }));
    await act(async () => chooseNewThreadEnvMode("worktree"));
    await vi.waitFor(() => {
      expect(listRefs).toHaveBeenCalledWith(expect.objectContaining({
        cwd: "/remote/git",
        machine: { nodeId: "remote", name: "Studio" },
      }));
    });
    const combobox = container.querySelector<HTMLElement>('[data-new-thread-toolbar] [role="combobox"]');
    expect(combobox?.getAttribute("aria-label")).toBe("Branch: From current branch");
    expect(target?.workspaceStrategy).toEqual({ type: "worktree", baseRef: "HEAD", startFromOrigin: true });
    expect(newThreadWorkspaceStrategy()).toEqual({ type: "worktree", baseRef: "HEAD", startFromOrigin: true });
  });

  it("shows a slow-loading warning after 5 s and auto-retries retryable provider-loading errors (#5526)", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: false });
    try {
      let resolveFirst!: (value: unknown) => void;
      command
        .mockImplementationOnce(() => new Promise((r) => { resolveFirst = r; }))
        .mockResolvedValueOnce({ ok: true, value: { machineNewThreadOptions: options } });
      await act(async () => root.render(<NewThreadMachinePicker />));
      await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
      expect(container.querySelector("[data-machine-options-slow]")).toBeNull();
      await act(async () => { await vi.advanceTimersByTimeAsync(MACHINE_OPTIONS_SLOW_MS + 50); });
      expect(container.querySelector("[data-machine-options-slow]")?.textContent).toContain("Still waiting for Studio to report providers");

      await act(async () => {
        resolveFirst({
          ok: false,
          error: {
            code: "unavailable",
            reason: "not_available",
            message: "providers are still loading (waiting on: codex)",
            retryable: true,
          },
        });
      });
      expect(container.querySelector("[data-machine-options-retrying]")?.textContent).toContain("waiting on: codex");
      await act(async () => { await vi.advanceTimersByTimeAsync(MACHINE_OPTIONS_RETRY_DELAYS_MS[0]! + 50); });
      expect(command).toHaveBeenCalledTimes(2);
      expect(readNewThreadDraft().remoteProviders).toEqual(providers);
    } finally {
      vi.useRealTimers();
    }
  });

  it("surfaces a macOS external-volume / TCC warning for the selected machine without duplicating the path", async () => {
    fleetMachines = [
      { status: { machine: { nodeId: "local", name: "Local" }, state: "online", path: null }, cached: false, sample: undefined },
      {
        status: { machine: { nodeId: "remote", name: "Studio" }, state: "online", path: "direct" },
        cached: false,
        sample: {
          admission: { running: 0, waiting: 0 },
          pressure: { level: "ok", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000 },
          foldersNotResponding: [
            {
              path: "/Volumes/T7/codex-state",
              since: "2026-12-12T00:00:00Z",
              likelyMacosPermission: true,
              hint: "Allow goat2-host in macOS System Settings > Privacy & Security > Removable Volumes or Full Disk Access.",
            },
          ],
        },
      },
      { status: { machine: { nodeId: "offline", name: "Offline" }, state: "offline", path: "direct" }, cached: true, sample: undefined },
    ];
    command.mockResolvedValue({ ok: true, value: { machineNewThreadOptions: options } });
    await act(async () => root.render(<NewThreadMachinePicker />));
    expect(container.querySelector("[data-machine-volume-warning]")).toBeNull();
    await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
    const warning = container.querySelector("[data-machine-volume-warning]");
    expect(warning?.textContent).toContain("Studio");
    expect(warning?.textContent).toContain("/Volumes/T7/codex-state");
    expect(warning?.textContent).toContain("Removable Volumes or Full Disk Access");
    expect(warning?.className).toContain("text-warning");
  });

  it("renders accessible Checkouts radiogroup for multi-checkout local repo, supports keyboard navigation, and records selection", async () => {
    const repoIdentity = {
      canonicalKey: "github.com/goat-si/goat",
      locator: { source: "git-remote", remoteName: "origin", remoteUrl: "https://github.com/goat-si/goat.git" },
    };
    setGoat2HostProjects([
      { ...project("goat-main", "/Users/dev/goat"), title: "goat", repositoryIdentity: repoIdentity } as unknown as Project,
      { ...project("goat-review", "/Users/dev/goat2_review"), title: "goat2_review", repositoryIdentity: repoIdentity } as unknown as Project,
    ]);
    targetNewThread(
      { environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("goat-main") },
      "github.com/goat-si/goat",
    );
    await act(async () => root.render(<NewThreadMachinePicker />));
    const trigger = container.querySelector<HTMLButtonElement>('button[aria-label="Run on"]');
    expect(trigger).not.toBeNull();
    await act(async () => { trigger!.click(); });

    const radiogroup = document.body.querySelector<HTMLElement>('[role="radiogroup"][data-group-checkout-switcher]');
    expect(radiogroup).not.toBeNull();
    const radios = Array.from(radiogroup!.querySelectorAll<HTMLButtonElement>('[role="radio"]'));
    expect(radios).toHaveLength(2);
    expect(radios[0]!.getAttribute("aria-checked")).toBe("true");
    expect(radios[0]!.tabIndex).toBe(0);
    expect(radios[1]!.getAttribute("aria-checked")).toBe("false");
    expect(radios[1]!.tabIndex).toBe(-1);

    // ArrowDown follows WAI-ARIA radiogroup semantics: moves focus AND updates checked selection & memory.
    radios[0]!.focus();
    await act(async () => {
      radios[0]!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    });
    expect(document.activeElement).toBe(radios[1]);
    expect(radios[1]!.getAttribute("aria-checked")).toBe("true");
    expect(radios[1]!.tabIndex).toBe(0);
    expect(radios[0]!.tabIndex).toBe(-1);
    expect(readNewThreadDraft().projectId).toBe("goat-review");
    expect(readGroupTarget("github.com/goat-si/goat")).toMatchObject({
      machineNodeId: null,
      projectId: "goat-review",
      workspaceRoot: "/Users/dev/goat2_review",
    });

    // Clicking option 0 selects and closes cleanly.
    await act(async () => { radios[0]!.click(); });
    expect(readNewThreadDraft().projectId).toBe("goat-main");
    expect(readGroupTarget("github.com/goat-si/goat")).toMatchObject({
      machineNodeId: null,
      projectId: "goat-main",
      workspaceRoot: "/Users/dev/goat",
    });
  });

  it("preserves remembered local target when remote options fetch fails and records remote only once fetch succeeds", async () => {
    const repoIdentity = {
      canonicalKey: "github.com/goat-si/goat",
      locator: { source: "git-remote", remoteName: "origin", remoteUrl: "https://github.com/goat-si/goat.git" },
    };
    const remoteGoat = { ...project("studio-goat", "/srv/studio/goat"), title: "goat", repositoryIdentity: repoIdentity } as unknown as Project;
    command
      .mockResolvedValueOnce({ ok: false, error: { message: "Studio offline" } })
      .mockResolvedValueOnce({ ok: true, value: { machineNewThreadOptions: { projects: [remoteGoat], providers, worktreeProjectIds: ["studio-goat"] } } });
    setGoat2HostProjects([
      { ...project("goat-main", "/Users/dev/goat"), title: "goat", repositoryIdentity: repoIdentity } as unknown as Project,
    ]);
    targetNewThread(
      { environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("goat-main") },
      "github.com/goat-si/goat",
    );
    await act(async () => root.render(<NewThreadMachinePicker />));

    // Switch to Studio whose options RPC fails — remembered local target must stay intact!
    await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
    expect(container.textContent).toContain("Studio offline");
    expect(readGroupTarget("github.com/goat-si/goat")).toMatchObject({
      machineNodeId: null,
      projectId: "goat-main",
      workspaceRoot: "/Users/dev/goat",
    });

    // Once Retry succeeds and matches `studio-goat`, group memory updates to the confirmed remote checkout.
    await act(async () => Array.from(container.querySelectorAll("button")).find((b) => b.textContent === "Retry")!.click());
    expect(readNewThreadDraft().projectId).toBe("studio-goat");
    expect(readGroupTarget("github.com/goat-si/goat")).toMatchObject({
      machineNodeId: "remote",
      machineName: "Studio",
      projectId: "studio-goat",
      workspaceRoot: "/srv/studio/goat",
    });
  });

  it("shows explicit offline status, clears stale remote providers when selected machine disconnects, and auto-reloads on reconnect (#4)", async () => {
    command.mockResolvedValue({ ok: true, value: { machineNewThreadOptions: options } });
    await act(async () => root.render(<NewThreadMachinePicker />));
    await act(async () => targetNewThreadMachine({ nodeId: "remote", name: "Studio" }));
    expect(readNewThreadDraft().remoteProviders).toEqual(providers);
    expect(container.querySelector("[data-machine-unavailable]")).toBeNull();
    expect(container.querySelector("[data-machine-offline-notice]")).toBeNull();

    // Machine disconnects while selected: stays visible with explicit offline badge & notice, clears stale providers.
    fleetMachines = [
      { status: { machine: { nodeId: "local", name: "Local" }, state: "online", path: null }, cached: false, sample: undefined },
      { status: { machine: { nodeId: "remote", name: "Studio" }, state: "offline", path: "direct" }, cached: true, sample: undefined },
      { status: { machine: { nodeId: "offline", name: "Offline" }, state: "offline", path: "direct" }, cached: true, sample: undefined },
    ];
    await act(async () => root.render(<NewThreadMachinePicker />));
    const trigger = container.querySelector<HTMLButtonElement>('button[aria-label="Run on"]');
    expect(trigger?.getAttribute("data-machine-unavailable")).toBe("true");
    expect(trigger?.querySelector("[data-machine-trigger-status]")?.textContent).toContain("Offline");
    expect(container.querySelector("[data-machine-offline-notice]")?.textContent).toContain("Studio");
    expect(container.querySelector("[data-machine-offline-notice]")?.textContent).toContain("Offline");
    expect(readNewThreadDraft().remoteProviders).toBeNull();

    // Machine comes back online: badge/notice clear and options automatically reload.
    command.mockClear();
    fleetMachines = defaultFleetMachines();
    await act(async () => root.render(<NewThreadMachinePicker />));
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-machine-unavailable]")).toBeNull();
    expect(container.querySelector("[data-machine-offline-notice]")).toBeNull();
    expect(readNewThreadDraft().remoteProviders).toEqual(providers);
  });
});
