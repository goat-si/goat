// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, MachineRef, Project } from "@goat2/contracts-rs";
import { V1I18n } from "../surfaces.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ClientFrame } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { DEFAULT_HOST_SETTINGS } from "./scopedHostSettings.ts";
import { DefaultMachineSection } from "../DefaultMachineSection.tsx";
import { useHostGeneralSettings } from "../generalSettingsHost.ts";
import { GlobalInstructionsCard } from "./general/GlobalInstructionsCard.tsx";
import { NotificationsSettingsMain } from "./NotificationsPage.tsx";
import { ProjectsGitSettingsMain } from "./ProjectsGitSettingsPage.tsx";
import { resolveSettingsMachineScope, SettingsScopeProvider } from "./settingsScope.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

const TWO_MACHINE_FLEET: FleetSnapshot = {
  machines: [
    { status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
    { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-10T00:00:00.000Z" }, cached: false },
  ],
};

const OPEN_SNAPSHOT = { connection: "open" as const, everConnected: true };
const cmdOk = (value: Record<string, unknown> = {}, reqId = "c-1") => ({ type: "command_result", reqId, ok: true, value });
const wait = (fn: () => void) => vi.waitFor(fn, { timeout: 10_000 });

function baseScopeMocks() {
  return {
    getSnapshot: () => OPEN_SNAPSHOT,
    subscribe: () => () => {},
    setDocumentHidden: vi.fn(),
    hasRemoteSettingsCapability: () => true,
    watchRemoteSettingsCapability: (cb: (enabled: boolean) => void) => { cb(true); return () => {}; },
    watchFleet: (cb: (feed: { snapshot: FleetSnapshot | null; unavailable: string | null }) => void) => {
      cb({ snapshot: TWO_MACHINE_FLEET, unavailable: null });
      return () => {};
    },
    watchHostCapability: (_field: string, cb: (value: boolean | null) => void) => { cb(true); return () => {}; },
    watchHostStatus: (cb: (s: { remoteSettings?: boolean; remoteMemory?: boolean; remoteProjects?: boolean; remoteSourceControl?: boolean }) => void) => {
      cb({ remoteSettings: true, remoteMemory: true, remoteProjects: true, remoteSourceControl: true });
      return () => {};
    },
    watchMachineSettings: (_m: MachineRef, cb: (s: { status: "live"; settings: typeof DEFAULT_HOST_SETTINGS; error: null }) => void) => {
      cb({ status: "live", settings: { ...DEFAULT_HOST_SETTINGS, goatBotAlerts: "needs_you" }, error: null });
      return () => {};
    },
  };
}

function makeProject(id: string, title: string, workspaceRoot: string): Project {
  return {
    id, title, workspaceRoot, defaultModelSelection: null, scripts: [],
    createdAt: "2026-12-01T00:00:00Z", updatedAt: "2026-12-01T00:00:00Z", archivedAt: null, deletedAt: null,
  };
}

function makeProjectsClient(overrides: Record<string, unknown> = {}) {
  return {
    ...baseScopeMocks(),
    forgeProviders: vi.fn(async () => cmdOk({ forgeProviders: [] }, "fp-1")),
    forgeGithubApp: vi.fn(async () => cmdOk({ forgeGithubApp: { hosts: [] } }, "gh-1")),
    watchSettings: (cb: (settings: typeof DEFAULT_HOST_SETTINGS) => void) => { cb(DEFAULT_HOST_SETTINGS); return () => {}; },
    watchProjectClones: (cb: (feed: { clones: []; unavailable: null }) => void) => { cb({ clones: [], unavailable: null }); return () => {}; },
    watchProjects: (cb: (feed: { projects: Project[]; unavailable: string | null }) => void) => { cb({ projects: [], unavailable: null }); return () => {}; },
    command: vi.fn(async () => cmdOk({ forgeProviders: [] })),
    ...overrides,
  } as unknown as HostClient;
}

function setFieldValue(el: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

const cleanups: Array<() => void> = [];

function mountWithScope(
  client: HostClient,
  pathname: string,
  children: ReactNode,
  selectedMachineId: string | null = MAC_B.nodeId,
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date("2026-12-10T00:00:00Z"), desktop: true, build: null }}>
        <V1I18n>
          <SettingsScopeProvider pathname={pathname} selectedMachineId={selectedMachineId} onSelectMachine={vi.fn()}>
            {children}
          </SettingsScopeProvider>
        </V1I18n>
      </HostProvider>,
    );
  });
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  return container;
}

beforeEach(() => { setWebLocaleForTest("en"); });
afterEach(() => { while (cleanups.length > 0) cleanups.pop()?.(); setWebLocaleForTest(null); });

describe("Settings remote parity", () => {
  it("S-1: GlobalInstructionsCard reads and writes MEMORY.md on the selected remote machine", async () => {
    const commands: Array<Record<string, unknown>> = [];
    const client = {
      ...baseScopeMocks(),
      command: vi.fn(async (body: Record<string, unknown>) => {
        commands.push(body);
        return body.type === "memory_read_file"
          ? cmdOk({ memoryFile: { path: "MEMORY.md", content: "# Remote rules", revision: "rev-b1" } }, "r-read")
          : cmdOk({ memoryFile: { path: "MEMORY.md", content: "# Remote updated", revision: "rev-b2" } }, "r-write");
      }),
    } as unknown as HostClient;

    const container = mountWithScope(client, "/settings/general", <GlobalInstructionsCard onOpenSettings={vi.fn()} />);

    let textarea: HTMLTextAreaElement | null = null;
    await wait(() => {
      textarea = container.querySelector<HTMLTextAreaElement>("[data-global-instructions-input]");
      expect(textarea?.value).toBe("# Remote rules");
    });
    expect(commands[0]).toMatchObject({ type: "memory_read_file", path: "MEMORY.md", machine: MAC_B });

    await act(async () => { setFieldValue(textarea!, "# Remote updated"); });
    const saveBtn = container.querySelector<HTMLButtonElement>("[data-global-instructions-save]");
    expect(saveBtn).not.toBeNull();
    await act(async () => { saveBtn?.click(); });

    await wait(() => expect(commands.some((cmd) => cmd.type === "memory_write_file")).toBe(true));
    expect(commands.find((cmd) => cmd.type === "memory_write_file")).toMatchObject({
      type: "memory_write_file", path: "MEMORY.md", content: "# Remote updated", machine: MAC_B,
    });
  });

  it("S-2: /settings/notifications is machine-scoped and forwards goatBotAlerts updates to the remote machine", async () => {
    const resolved = resolveSettingsMachineScope({
      pathname: "/settings/notifications",
      selectedMachineId: MAC_B.nodeId,
      machines: [
        { nodeId: MAC_A.nodeId, name: MAC_A.name, ref: MAC_A, isLocal: true, online: true, state: "online" },
        { nodeId: MAC_B.nodeId, name: MAC_B.name, ref: MAC_B, isLocal: false, online: true, state: "online" },
      ],
      fleetLoaded: true,
      remoteSettingsSupported: true,
    });
    expect(resolved).toMatchObject({ deviceOnly: false, visible: true, scope: { kind: "environment" } });

    const updates: Array<Record<string, unknown>> = [];
    const record = (reqId: string) => vi.fn(async (body: Record<string, unknown>) => {
      updates.push(body);
      return { type: "command_result", reqId, ok: true };
    });
    const client = {
      ...baseScopeMocks(),
      watchSettings: (cb: (settings: typeof DEFAULT_HOST_SETTINGS) => void) => { cb({ ...DEFAULT_HOST_SETTINGS, goatBotAlerts: "off" }); return () => {}; },
      updateSettings: record("u-1"),
      command: record("c-1"),
    } as unknown as HostClient;

    const container = mountWithScope(client, "/settings/notifications", <NotificationsSettingsMain />);
    await wait(() => expect(container.querySelector("[data-settings-scope-sentence]")).not.toBeNull());

    let trigger: HTMLButtonElement | null = null;
    await wait(() => {
      trigger = container.querySelector<HTMLButtonElement>('#goat-bot-alerts [role="combobox"]');
      expect(trigger).not.toBeNull();
    });
    await act(async () => { trigger?.click(); });
    let offOption: HTMLElement | null = null;
    await wait(() => {
      offOption = Array.from(document.body.querySelectorAll<HTMLElement>('[role="option"]')).find((el) => el.textContent?.trim() === "Off") ?? null;
      expect(offOption).not.toBeNull();
    });
    await act(async () => { offOption?.click(); });

    await wait(() => expect(updates.length).toBeGreaterThan(0));
    expect(updates[0]).toMatchObject({ goatBotAlerts: "off", machine: MAC_B });
  }, 15_000);

  it("S-4: ProjectsGitSettingsMain watches remote projects and forwards machine on AddProjectCard commands", async () => {
    const watchCalls: Array<MachineRef | undefined> = [];
    const commands: Array<Record<string, unknown>> = [];
    const remoteProject = makeProject("prj-remote", "remote-repo", "/srv/remote-repo");
    const client = makeProjectsClient({
      watchProjects: (cb: (feed: { projects: Project[]; unavailable: string | null }) => void, machine?: MachineRef) => {
        watchCalls.push(machine);
        cb({ projects: machine?.nodeId === MAC_B.nodeId ? [remoteProject] : [], unavailable: null });
        return () => {};
      },
      command: vi.fn(async (body: Record<string, unknown>) => {
        commands.push(body);
        return body.type === "open_project_folder"
          ? cmdOk({ projectOpened: { project: makeProject("prj-new", "api", "/srv/api"), created: true } }, "op-1")
          : cmdOk({ forgeProviders: [] });
      }),
    });

    const onSelectProject = vi.fn();
    const container = mountWithScope(client, "/settings/projects-git", <ProjectsGitSettingsMain projectId={null} onSelectProject={onSelectProject} />);

    // Must subscribe with remote machine (never local undefined)
    expect(watchCalls).toEqual([MAC_B]);
    expect(container.querySelector('[data-project-row="prj-remote"]')?.textContent).toContain("remote-repo");
    const hint = container.querySelectorAll("[data-projects-remote-hint]");
    expect(hint).toHaveLength(1);
    expect(hint[0]?.textContent).toContain("Project details open only in GOAT on Mac B");

    const addBtn = container.querySelector<HTMLButtonElement>("[data-projects-add-toggle]");
    expect(addBtn).not.toBeNull();
    await act(async () => { addBtn?.click(); });

    // Clone tab is hidden for remote machines
    const cardButtons = Array.from(container.querySelectorAll<HTMLButtonElement>("[data-add-project-card] button"));
    expect(cardButtons.some((b) => b.textContent?.trim() === "Clone repository")).toBe(false);

    const folderInput = container.querySelector<HTMLInputElement>("#add-project-folder-input");
    expect(folderInput).not.toBeNull();
    await act(async () => { setFieldValue(folderInput!, "/srv/api"); });
    await act(async () => { cardButtons.find((b) => b.textContent?.trim() === "Add project")?.click(); });

    await wait(() => expect(commands.some((cmd) => cmd.type === "open_project_folder")).toBe(true));
    expect(commands.find((cmd) => cmd.type === "open_project_folder")).toMatchObject({
      type: "open_project_folder", workspaceRoot: "/srv/api", machine: MAC_B,
    });
    expect(onSelectProject).not.toHaveBeenCalled();
  }, 15_000);

  it("imports from the Codex folder of the machine Projects & Git shows (#7315)", async () => {
    const commands: Array<Record<string, unknown>> = [];
    const client = makeProjectsClient({
      command: vi.fn(async (body: Record<string, unknown>) => {
        commands.push(body);
        return { type: "command_result", reqId: "c-1", ok: false, error: { code: "unavailable", reason: "remote_outdated", message: "Update GOAT 2 on Mac B.", retryable: false } };
      }),
    });
    const listed = async (machineId: string) => {
      commands.length = 0;
      const container = mountWithScope(client, "/settings/projects-git", <ProjectsGitSettingsMain projectId={null} onSelectProject={vi.fn()} />, machineId);
      await act(async () => container.querySelector<HTMLButtonElement>("[data-projects-import-codex]")!.click());
      await wait(() => expect(commands.some((cmd) => cmd.type === "list_codex_threads")).toBe(true));
      return commands.find((cmd) => cmd.type === "list_codex_threads");
    };
    expect(await listed(MAC_B.nodeId)).toMatchObject({ type: "list_codex_threads", machine: MAC_B });
    await wait(() => expect(document.querySelector("[data-codex-import]")?.textContent).toContain("Import from Codex on Mac B"));
    expect(document.querySelector('[data-codex-import] [role="alert"]')?.textContent).toBe("Update GOAT 2 on Mac B.");
    // This machine's own folder: no machine on the frame, and the first dialog is gone.
    expect(await listed(MAC_A.nodeId)).not.toHaveProperty("machine");
    expect(document.querySelectorAll("[data-codex-import]")).toHaveLength(1);
    await act(async () => document.querySelector<HTMLButtonElement>('[data-codex-import] [data-slot="dialog-action"]')!.click());
    expect(document.querySelector("[data-codex-import]")).toBeNull();
  }, 15_000);

  it("shows no remote hint where project details open", () => {
    const client = makeProjectsClient({
      watchProjects: (cb: (feed: { projects: Project[]; unavailable: string | null }) => void) => {
        cb({ projects: [makeProject("prj-local", "local-repo", "/srv/local-repo")], unavailable: null });
        return () => {};
      },
    });
    const onSelectProject = vi.fn();
    const container = mountWithScope(
      client, "/settings/projects-git",
      <ProjectsGitSettingsMain projectId={null} onSelectProject={onSelectProject} />,
      MAC_A.nodeId,
    );
    expect(container.querySelector("[data-projects-remote-hint]")).toBeNull();
    act(() => container.querySelector<HTMLElement>('[data-project-row="prj-local"]')?.click());
    expect(onSelectProject).toHaveBeenCalledWith("prj-local");
  });
});

describe("Projects & Git: missing workspace folder", () => {
  const ROOT = "/demo/project";
  type Answer = Awaited<ReturnType<HostClient["command"]>>;
  const refusal = (code: string, reason: string, message: string) =>
    ({ type: "command_result", reqId: "r", ok: false, error: { code, reason, message, retryable: false } }) as Answer;
  const banner = (c: ParentNode) => c.querySelector<HTMLElement>("[data-project-folder-missing]");
  const checkouts = (c: ParentNode) => c.querySelector<HTMLElement>("[data-project-checkouts-card]");
  const button = (parent: ParentNode | null, label: string) =>
    Array.from(parent?.querySelectorAll("button") ?? []).find((b) => b.textContent?.trim() === label);
  const press = async (target: HTMLButtonElement | undefined) => {
    expect(target).toBeDefined();
    await act(async () => target?.click());
  };

  function renderProject(answer: (body: { type: string; repo?: string; partialPath?: string }) => Answer | null) {
    const world = demoWorld();
    world.projects = [makeProject("project-demo", "Demo Repo", ROOT)];
    const fake = new FakeHost(world, { runStepMs: 60_000, now: () => "2026-12-01T00:00:00.000Z" });
    fake.enableWorktreeInventoryScene();
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const original = client.command.bind(client);
    const listed: Array<string | undefined> = [];
    const browsed: Array<string | undefined> = [];
    vi.spyOn(client, "command").mockImplementation(async (body, ...rest) => {
      if (body.type === "list_worktrees") listed.push(body.repo);
      if (body.type === "browse_directory") browsed.push(body.partialPath);
      return answer(body) ?? original(body, ...rest);
    });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onSelectProject = vi.fn();
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date("2026-12-01T00:00:00Z"), desktop: true, build: null }}>
          <V1I18n><ProjectsGitSettingsMain projectId="project-demo" onSelectProject={onSelectProject} /></V1I18n>
        </HostProvider>,
      );
    });
    cleanups.push(() => { act(() => root.unmount()); container.remove(); client.close(); });
    return { container, listed, browsed, sent: (type: ClientFrame["type"]) => fake.received.filter((f) => f.type === type), onSelectProject };
  }

  const refused = (message: string, browse: () => Answer) => (body: { type: string; repo?: string; partialPath?: string }) => {
    if (body.type === "list_worktrees" && body.repo === ROOT) return refusal("invalid_request", "invalid_request", message);
    return body.type === "browse_directory" && body.partialPath === `${ROOT}/` ? browse() : null;
  };
  const gone = () => refusal("not_found", "path_missing", "The folder does not exist.");
  const NOT_GIT = `${ROOT} is not inside a git repository.`;

  it.each([[NOT_GIT], ["managed worktree identity changed"]])(
    "offers Change folder when the host answers %s and the folder is gone, with one list_worktrees call per folder",
    async (message) => {
      const { container, listed, browsed, sent } = renderProject(refused(message, gone));
      await wait(() => expect(banner(container)?.textContent).toContain("GOAT can't find this folder."));
      expect(listed).toEqual([ROOT]);
      expect(browsed).toEqual([`${ROOT}/`]);
      expect(container.querySelector("[data-project-general-card]")?.contains(banner(container))).toBe(true);
      expect(checkouts(container)?.textContent).toContain("Missing on disk");
      expect(checkouts(container)?.textContent).not.toContain("not a git repository");

      await press(button(banner(container), "Change folder"));
      const input = container.querySelector<HTMLInputElement>('input[aria-label="Workspace folder path"]')!;
      expect(input.value).toBe(ROOT);
      expect(button(banner(container), "Change folder")).toBeUndefined();
      await act(async () => { setFieldValue(input, "/demo/moved"); });
      await press(button(container.querySelector("[data-workspace-root-editor]"), "Save folder"));
      await wait(() => expect(banner(container)).toBeNull());
      expect(sent("update_project").at(-1)).toMatchObject({ workspaceRoot: "/demo/moved" });
      await wait(() => expect(listed).toEqual([ROOT, "/demo/moved"]));
    },
    15_000,
  );

  it("asks before Remove deletes the project", async () => {
    const { container, sent, onSelectProject } = renderProject(refused(NOT_GIT, gone));
    await wait(() => expect(banner(container)).not.toBeNull());
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    await press(button(banner(container), "Remove"));
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining('Remove project "Demo Repo"'));
    expect(sent("delete_project")).toHaveLength(0);
    confirm.mockReturnValue(true);
    await press(button(banner(container), "Remove"));
    await wait(() => expect(onSelectProject).toHaveBeenCalledWith(null));
    expect(sent("delete_project")).toHaveLength(1);
  }, 15_000);

  it.each([
    ["the folder exists", () => cmdOk({ directoryBrowse: { parentPath: ROOT, entries: [] } }, "r") as Answer],
    ["it cannot be read", () => refusal("failed_precondition", "read_directory_failed", "The folder could not be read.")],
    ["the host is too old", () => refusal("unavailable", "not_available", "Not available.")],
    ["the check fails", (): Answer => { throw new Error("connection lost"); }],
  ])("keeps the not-a-repository note when %s", async (_case, browse) => {
    const { container, browsed } = renderProject(refused(NOT_GIT, browse));
    await wait(() => expect(checkouts(container)?.textContent).toContain("This workspace folder is not a git repository."));
    expect(browsed).toHaveLength(1);
    expect(banner(container)).toBeNull();
  }, 15_000);

  it("follows a missing main row through Refresh, and leaves a missing linked worktree alone", async () => {
    const inventory = (missing: boolean) => {
      const row = { repository: ROOT, branch: "main", main: true, managed: false, threads: [], dirtyCount: 0, aheadCount: 0, projectId: "project-demo", sizeBytes: null, lastUsedAt: null, cleanup: null };
      const worktrees = [{ ...row, path: ROOT, missing }, { ...row, path: `${ROOT}/linked`, main: false, missing: true }];
      return cmdOk({ worktreeInventory: { worktrees, snapshots: [], truncated: false } }, "r") as unknown as Answer;
    };
    let missing = false;
    const { container, browsed } = renderProject((body) => (body.type === "list_worktrees" ? inventory(missing) : null));
    await wait(() => expect(checkouts(container)?.textContent).toContain("Missing on disk"));
    expect(banner(container)).toBeNull();
    missing = true;
    await press(button(checkouts(container), "Refresh"));
    await wait(() => expect(banner(container)).not.toBeNull());
    missing = false;
    await press(button(checkouts(container), "Refresh"));
    await wait(() => expect(banner(container)).toBeNull());
    expect(browsed).toHaveLength(0);
  }, 15_000);
});

it("only enables the default machine for a destination that reports the key and waits for its readback", async () => {
  let frame!: (value: { status: "live"; settings: typeof DEFAULT_HOST_SETTINGS }) => void;
  const command = vi.fn().mockResolvedValue({ ok: true });
  const client = {
    ...baseScopeMocks(), command,
    watchMachineSettings(machine: MachineRef, cb: typeof frame) {
      expect(machine).toEqual(MAC_B);
      frame = cb;
      return () => {};
    },
  } as unknown as HostClient;
  function Page() { return <DefaultMachineSection host={useHostGeneralSettings()} />; }
  const container = mountWithScope(client, "/settings/general", <Page />);
  const { defaultExecutionMachine: _ignored, ...legacy } = DEFAULT_HOST_SETTINGS;
  act(() => frame({ status: "live", settings: legacy }));
  const select = container.querySelector<HTMLSelectElement>('[aria-label="Default machine"]')!;
  expect(select.disabled).toBe(true);
  expect(container.textContent).toContain("Update Mac B to choose a default machine.");
  act(() => frame({ status: "live", settings: DEFAULT_HOST_SETTINGS }));
  expect(select.disabled).toBe(false);
  await act(async () => {
    select.value = MAC_A.nodeId;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(command).toHaveBeenCalledWith({ type: "update_settings", machine: MAC_B, defaultExecutionMachine: MAC_A.nodeId });
  expect(select.value).toBe("last");
  act(() => frame({ status: "live", settings: { ...DEFAULT_HOST_SETTINGS, defaultExecutionMachine: MAC_A.nodeId } }));
  expect(select.value).toBe(MAC_A.nodeId);
});
