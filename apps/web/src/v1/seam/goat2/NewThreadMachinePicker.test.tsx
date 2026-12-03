// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, ServerProviderEntry } from "@goat2/contracts-rs";
import { ProjectId } from "@goat/contracts";
import { NewThreadMachinePicker } from "./NewThreadMachinePicker";
import { NewThreadHero, useNewThreadTarget } from "./NewThreadHero";
import { NewThreadToolbar } from "./NewThreadToolbar";
import { setWebLocaleForTest } from "../../../i18n";
import { updateProjectOnHost } from "../state/projects";
import { useHandleNewThread } from "../hooks/useHandleNewThread";
import type { HostClient } from "../../../host/client";
import { setGoat2RefsClient } from "../state/vcs";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { __resetNewThreadDraftForTests, chooseNewThreadEnvMode, LAST_USED_PROJECT_STORAGE_KEY, listedProjects, newThreadCwd, newThreadProject, newThreadWorkspaceStrategy, readNewThreadDraft, setGoat2HostProjects, setNewThreadWorkspace, targetNewThread, targetNewThreadMachine } from "./newThreadDraft";

const command = vi.fn();
const listRefs = vi.fn();
const gitStatus = vi.fn();
const subscribe = vi.fn(() => () => {});
const client = { command, listRefs, gitStatus, subscribe, getSnapshot: () => ({ connection: "open" }) };
vi.mock("../../../host/HostProvider.tsx", () => ({ useClient: () => client, useOptionalHostClient: () => null, getActiveHostClient: () => null }));
vi.mock("../../../fleet/useFleetFeed.ts", () => ({ useFleetFeed: () => ({ live: true, snapshot: { machines: [
  { status: { machine: { nodeId: "local", name: "Local" }, state: "online", path: null }, cached: false },
  { status: { machine: { nodeId: "remote", name: "Studio" }, state: "online", path: "direct" }, cached: false },
  { status: { machine: { nodeId: "offline", name: "Offline" }, state: "offline", path: "direct" }, cached: true },
] } }) }));

const project = (id: string, root: string): Project => ({ id, title: id, workspaceRoot: root, defaultModelSelection: null, scripts: [], createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" });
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
  it("offers only online remote machines and retries a failed options request inline", async () => {
    command.mockResolvedValueOnce({ ok: false, error: { message: "Studio unavailable" } }).mockResolvedValueOnce({ ok: true, value: { machineNewThreadOptions: options } });
    setGoat2HostProjects([{ ...project("local", "/local"), defaultThreadEnvMode: "worktree" }]);
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("local") });
    await act(async () => root.render(<NewThreadMachinePicker />));
    expect(Array.from(container.querySelectorAll("option")).map((o) => o.textContent)).toEqual(["This machine", "Studio"]);
    await act(async () => { const select = container.querySelector("select")!; select.value = "remote"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(container.textContent).toContain("Studio unavailable");
    expect(readNewThreadDraft().hostProjects).toEqual([]);
    await act(async () => container.querySelector("button")!.click());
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
    act(() => { const select = container.querySelector<HTMLSelectElement>('select[aria-label="Project"]')!; select.value = "git"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    act(() => chooseNewThreadEnvMode("worktree"));
    await act(async () => root.render(<><NewThreadHero /><NewThreadToolbar /><Probe /></>));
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
    await act(async () => {
      const select = container.querySelector("select")!;
      select.value = "remote";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    let target: ReturnType<typeof useNewThreadTarget> | undefined;
    function Probe() { target = useNewThreadTarget(); return null; }
    await act(async () => root.render(<><NewThreadHero /><NewThreadToolbar /><Probe /></>));
    await act(async () => {
      const select = container.querySelector<HTMLSelectElement>('select[aria-label="Project"]')!;
      select.value = "git";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => {
      chooseNewThreadEnvMode("worktree");
    });
    await vi.waitFor(() => {
      expect(container.querySelector<HTMLElement>('[role="combobox"]')?.getAttribute("aria-label")).toBe("Branch: From main (remote)");
    });

    // list_refs went out with the remote machine and remote project cwd; no local git_status ran.
    expect(listRefs).toHaveBeenCalledWith(expect.objectContaining({
      cwd: "/remote/git",
      machine: { nodeId: "remote", name: "Studio" },
    }));
    expect(gitStatus).not.toHaveBeenCalled();

    // v1 resolveDefaultWorktreeBaseBranch prefers isDefault ("main") over current ("feature/remote").
    const combobox = container.querySelector<HTMLElement>('[role="combobox"]');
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
    await act(async () => {
      const select = container.querySelector("select")!;
      select.value = "remote";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    let target: ReturnType<typeof useNewThreadTarget> | undefined;
    function Probe() { target = useNewThreadTarget(); return null; }
    await act(async () => root.render(<><NewThreadHero /><NewThreadToolbar /><Probe /></>));
    await act(async () => {
      const select = container.querySelector<HTMLSelectElement>('select[aria-label="Project"]')!;
      select.value = "git";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => chooseNewThreadEnvMode("worktree"));
    await vi.waitFor(() => {
      expect(listRefs).toHaveBeenCalledWith(expect.objectContaining({
        cwd: "/remote/git",
        machine: { nodeId: "remote", name: "Studio" },
      }));
    });
    const combobox = container.querySelector<HTMLElement>('[role="combobox"]');
    expect(combobox?.getAttribute("aria-label")).toBe("Branch: From current branch");
    expect(target?.workspaceStrategy).toEqual({ type: "worktree", baseRef: "HEAD", startFromOrigin: true });
    expect(newThreadWorkspaceStrategy()).toEqual({ type: "worktree", baseRef: "HEAD", startFromOrigin: true });
  });
});
