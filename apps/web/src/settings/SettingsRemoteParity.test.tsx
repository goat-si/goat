// @vitest-environment jsdom
// Cycle 3 remote parity regression tests:
// - S-1: GlobalInstructionsCard scopes MEMORY.md read/write to the selected remote machine.
// - S-2: NotificationsSettingsMain is machine-scoped (not device-only) and forwards update_settings to remote.
// - S-4: ProjectsGitSettingsMain & AddProjectCard scope watchProjects, browse_directory, and project creation to remote.
// Projects & Git also covers a project whose workspace folder is missing (recovery banner in the drill-down).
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
import {
  resolveSettingsMachineScope,
  SettingsScopeProvider,
} from "./settingsScope.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

const TWO_MACHINE_FLEET: FleetSnapshot = {
  machines: [
    {
      status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null },
      cached: false,
    },
    {
      status: {
        machine: MAC_B,
        state: "online",
        path: "direct",
        directRoute: null,
        lastSeenAt: "2026-12-10T00:00:00.000Z",
      },
      cached: false,
    },
  ],
};

const OPEN_SNAPSHOT = { connection: "open" as const, everConnected: true };

function baseScopeMocks() {
  return {
    getSnapshot: () => OPEN_SNAPSHOT,
    subscribe: () => () => {},
    setDocumentHidden: vi.fn(),
    hasRemoteSettingsCapability: () => true,
    watchRemoteSettingsCapability: (cb: (enabled: boolean) => void) => {
      cb(true);
      return () => {};
    },
    watchFleet: (cb: (feed: { snapshot: FleetSnapshot | null; unavailable: string | null }) => void) => {
      cb({ snapshot: TWO_MACHINE_FLEET, unavailable: null });
      return () => {};
    },
    watchHostCapability: (_field: string, cb: (value: boolean | null) => void) => {
      cb(true);
      return () => {};
    },
    watchHostStatus: (
      cb: (status: {
        remoteSettings?: boolean;
        remoteMemory?: boolean;
        remoteProjects?: boolean;
        remoteSourceControl?: boolean;
      }) => void,
    ) => {
      cb({ remoteSettings: true, remoteMemory: true, remoteProjects: true, remoteSourceControl: true });
      return () => {};
    },
    watchMachineSettings: (
      _machine: MachineRef,
      cb: (state: { status: "live"; settings: typeof DEFAULT_HOST_SETTINGS; error: null }) => void,
    ) => {
      cb({ status: "live", settings: { ...DEFAULT_HOST_SETTINGS, goatBotAlerts: "needs_you" }, error: null });
      return () => {};
    },
  };
}

function makeProject(id: string, title: string, workspaceRoot: string): Project {
  return {
    id,
    title,
    workspaceRoot,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
    archivedAt: null,
    deletedAt: null,
  };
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
      <HostProvider
        value={{
          client,
          now: () => new Date("2026-12-10T00:00:00Z"),
          desktop: true,
          build: null,
        }}
      >
        <V1I18n>
          <SettingsScopeProvider
            pathname={pathname}
            selectedMachineId={selectedMachineId}
            onSelectMachine={vi.fn()}
          >
            {children}
          </SettingsScopeProvider>
        </V1I18n>
      </HostProvider>,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

beforeEach(() => {
  setWebLocaleForTest("en");
});

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  setWebLocaleForTest(null);
});

describe("Settings remote parity (Cycle 3)", () => {
  it("S-1: GlobalInstructionsCard reads and writes MEMORY.md on the selected remote machine", async () => {
    const commands: Array<Record<string, unknown>> = [];
    const client = {
      ...baseScopeMocks(),
      command: vi.fn(async (body: Record<string, unknown>) => {
        commands.push(body);
        if (body.type === "memory_read_file") {
          return {
            type: "command_result",
            reqId: "r-read",
            ok: true,
            value: { memoryFile: { path: "MEMORY.md", content: "# Remote rules", revision: "rev-b1" } },
          };
        }
        return {
          type: "command_result",
          reqId: "r-write",
          ok: true,
          value: { memoryFile: { path: "MEMORY.md", content: "# Remote updated", revision: "rev-b2" } },
        };
      }),
    } as unknown as HostClient;

    const container = mountWithScope(
      client,
      "/settings/general",
      <GlobalInstructionsCard onOpenSettings={vi.fn()} />,
    );

    let textarea: HTMLTextAreaElement | null = null;
    await vi.waitFor(() => {
      textarea = container.querySelector<HTMLTextAreaElement>("[data-global-instructions-input]");
      expect(textarea?.value).toBe("# Remote rules");
    });

    expect(commands[0]).toMatchObject({
      type: "memory_read_file",
      path: "MEMORY.md",
      machine: MAC_B,
    });

    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
      setter?.call(textarea, "# Remote updated");
      textarea?.dispatchEvent(new Event("input", { bubbles: true }));
    });

    const saveBtn = container.querySelector<HTMLButtonElement>("[data-global-instructions-save]");
    expect(saveBtn).not.toBeNull();
    await act(async () => {
      saveBtn?.click();
    });

    await vi.waitFor(() => {
      expect(commands.some((cmd) => cmd.type === "memory_write_file")).toBe(true);
    });
    const writeCmd = commands.find((cmd) => cmd.type === "memory_write_file");
    expect(writeCmd).toMatchObject({
      type: "memory_write_file",
      path: "MEMORY.md",
      content: "# Remote updated",
      machine: MAC_B,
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
    expect(resolved.deviceOnly).toBe(false);
    expect(resolved.visible).toBe(true);
    expect(resolved.scope.kind).toBe("environment");

    const updates: Array<Record<string, unknown>> = [];
    const client = {
      ...baseScopeMocks(),
      watchSettings: (cb: (settings: typeof DEFAULT_HOST_SETTINGS) => void) => {
        cb({ ...DEFAULT_HOST_SETTINGS, goatBotAlerts: "off" });
        return () => {};
      },
      updateSettings: vi.fn(async (body: Record<string, unknown>) => {
        updates.push(body);
        return { type: "command_result", reqId: "u-1", ok: true };
      }),
      command: vi.fn(async (body: Record<string, unknown>) => {
        updates.push(body);
        return { type: "command_result", reqId: "c-1", ok: true };
      }),
    } as unknown as HostClient;

    const container = mountWithScope(
      client,
      "/settings/notifications",
      <NotificationsSettingsMain />,
    );

    // Scope sentence should be rendered on Notifications settings page
    await vi.waitFor(() => {
      expect(container.querySelector("[data-settings-scope-sentence]")).not.toBeNull();
    });

    // Open Bot alerts select dropdown and choose "Off"
    let trigger: HTMLButtonElement | null = null;
    await vi.waitFor(() => {
      trigger = container.querySelector<HTMLButtonElement>('#goat-bot-alerts [role="combobox"]');
      expect(trigger).not.toBeNull();
    });
    await act(async () => {
      trigger?.click();
    });
    let offOption: HTMLElement | null = null;
    await vi.waitFor(() => {
      offOption = Array.from(document.body.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (el) => el.textContent?.trim() === "Off",
      ) ?? null;
      expect(offOption).not.toBeNull();
    });
    await act(async () => {
      offOption?.click();
    });

    await vi.waitFor(() => {
      expect(updates.length).toBeGreaterThan(0);
    });
    expect(updates[0]).toMatchObject({
      goatBotAlerts: "off",
      machine: MAC_B,
    });
  });

  it("S-4: ProjectsGitSettingsMain watches remote projects and forwards machine on AddProjectCard commands", async () => {
    const watchCalls: Array<MachineRef | undefined> = [];
    const commands: Array<Record<string, unknown>> = [];
    const remoteProject = makeProject("prj-remote", "remote-repo", "/srv/remote-repo");
    const client = {
      ...baseScopeMocks(),
      forgeProviders: vi.fn(async () => ({
        type: "command_result",
        reqId: "fp-1",
        ok: true,
        value: { forgeProviders: [] },
      })),
      forgeGithubApp: vi.fn(async () => ({
        type: "command_result",
        reqId: "gh-1",
        ok: true,
        value: { forgeGithubApp: { hosts: [] } },
      })),
      watchSettings: (cb: (settings: typeof DEFAULT_HOST_SETTINGS) => void) => {
        cb(DEFAULT_HOST_SETTINGS);
        return () => {};
      },
      watchProjectClones: (cb: (feed: { clones: []; unavailable: null }) => void) => {
        cb({ clones: [], unavailable: null });
        return () => {};
      },
      watchProjects: (cb: (feed: { projects: Project[]; unavailable: string | null }) => void, machine?: MachineRef) => {
        watchCalls.push(machine);
        cb({ projects: machine?.nodeId === MAC_B.nodeId ? [remoteProject] : [], unavailable: null });
        return () => {};
      },
      command: vi.fn(async (body: Record<string, unknown>) => {
        commands.push(body);
        if (body.type === "open_project_folder") {
          return {
            type: "command_result",
            reqId: "op-1",
            ok: true,
            value: { projectOpened: { project: makeProject("prj-new", "api", "/srv/api"), created: true } },
          };
        }
        return { type: "command_result", reqId: "c-1", ok: true, value: { forgeProviders: [] } };
      }),
    } as unknown as HostClient;

    const onSelectProject = vi.fn();
    const container = mountWithScope(
      client,
      "/settings/projects-git",
      <ProjectsGitSettingsMain projectId={null} onSelectProject={onSelectProject} />,
    );

    // Must subscribe with remote machine (never local undefined)
    expect(watchCalls).toEqual([MAC_B]);
    expect(container.querySelector('[data-project-row="prj-remote"]')?.textContent).toContain("remote-repo");
    // One line says why the rows do not open here.
    const hint = container.querySelectorAll("[data-projects-remote-hint]");
    expect(hint).toHaveLength(1);
    expect(hint[0]?.textContent).toContain("Project details open only in GOAT on Mac B");

    // Open AddProjectCard
    const addBtn = container.querySelector<HTMLButtonElement>("[data-projects-add-toggle]");
    expect(addBtn).not.toBeNull();
    await act(async () => {
      addBtn?.click();
    });

    // Clone tab is hidden for remote machines
    const buttons = Array.from(container.querySelectorAll<HTMLButtonElement>("[data-add-project-card] button"));
    expect(buttons.some((b) => b.textContent?.trim() === "Clone repository")).toBe(false);

    // Submitting a folder path forwards `machine: MAC_B`
    const folderInput = container.querySelector<HTMLInputElement>("#add-project-folder-input");
    expect(folderInput).not.toBeNull();
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(folderInput, "/srv/api");
      folderInput?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const submitBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("[data-add-project-card] button")).find(
      (b) => b.textContent?.trim() === "Add project",
    );
    await act(async () => {
      submitBtn?.click();
    });

    await vi.waitFor(() => {
      expect(commands.some((cmd) => cmd.type === "open_project_folder")).toBe(true);
    });
    expect(commands.find((cmd) => cmd.type === "open_project_folder")).toMatchObject({
      type: "open_project_folder",
      workspaceRoot: "/srv/api",
      machine: MAC_B,
    });
    // Remote creation does not drill down into local-only ProjectDetails
    expect(onSelectProject).not.toHaveBeenCalled();
  });

  it("imports from the Codex folder of the machine Projects & Git shows (#7315)", async () => {
    const commands: Array<Record<string, unknown>> = [];
    const client = {
      ...baseScopeMocks(),
      forgeProviders: vi.fn(async () => ({ type: "command_result", reqId: "fp-1", ok: true, value: { forgeProviders: [] } })),
      forgeGithubApp: vi.fn(async () => ({ type: "command_result", reqId: "gh-1", ok: true, value: { forgeGithubApp: { hosts: [] } } })),
      watchSettings: (cb: (settings: typeof DEFAULT_HOST_SETTINGS) => void) => { cb(DEFAULT_HOST_SETTINGS); return () => {}; },
      watchProjects: (cb: (feed: { projects: Project[]; unavailable: string | null }) => void) => { cb({ projects: [], unavailable: null }); return () => {}; },
      command: vi.fn(async (body: Record<string, unknown>) => {
        commands.push(body);
        return { type: "command_result", reqId: "c-1", ok: false, error: { code: "unavailable", reason: "remote_outdated", message: "Update GOAT 2 on Mac B.", retryable: false } };
      }),
    } as unknown as HostClient;
    const listed = async (machineId: string) => {
      commands.length = 0;
      const container = mountWithScope(client, "/settings/projects-git", <ProjectsGitSettingsMain projectId={null} onSelectProject={vi.fn()} />, machineId);
      await act(async () => container.querySelector<HTMLButtonElement>("[data-projects-import-codex]")!.click());
      await vi.waitFor(() => expect(commands.some((cmd) => cmd.type === "list_codex_threads")).toBe(true), { timeout: 10_000 });
      return commands.find((cmd) => cmd.type === "list_codex_threads");
    };
    expect(await listed(MAC_B.nodeId)).toMatchObject({ type: "list_codex_threads", machine: MAC_B });
    await vi.waitFor(() => expect(document.querySelector("[data-codex-import]")?.textContent).toContain("Import from Codex on Mac B"));
    expect(document.querySelector('[data-codex-import] [role="alert"]')?.textContent).toBe("Update GOAT 2 on Mac B.");
    // This machine's own folder: no machine on the frame, and the first dialog is gone.
    expect(await listed(MAC_A.nodeId)).not.toHaveProperty("machine");
    expect(document.querySelectorAll("[data-codex-import]")).toHaveLength(1);
    await act(async () => document.querySelector<HTMLButtonElement>('[data-codex-import] [data-slot="dialog-action"]')!.click());
    expect(document.querySelector("[data-codex-import]")).toBeNull();
  });

  it("shows no remote hint where project details open", () => {
    const client = {
      ...baseScopeMocks(),
      forgeProviders: vi.fn(async () => ({ type: "command_result", reqId: "fp-1", ok: true, value: { forgeProviders: [] } })),
      forgeGithubApp: vi.fn(async () => ({ type: "command_result", reqId: "gh-1", ok: true, value: { forgeGithubApp: { hosts: [] } } })),
      watchSettings: (cb: (settings: typeof DEFAULT_HOST_SETTINGS) => void) => {
        cb(DEFAULT_HOST_SETTINGS);
        return () => {};
      },
      watchProjects: (cb: (feed: { projects: Project[]; unavailable: string | null }) => void) => {
        cb({ projects: [makeProject("prj-local", "local-repo", "/srv/local-repo")], unavailable: null });
        return () => {};
      },
      command: vi.fn(async () => ({ type: "command_result", reqId: "c-1", ok: true, value: { forgeProviders: [] } })),
    } as unknown as HostClient;
    const onSelectProject = vi.fn();
    const container = mountWithScope(
      client,
      "/settings/projects-git",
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
  const banner = (container: ParentNode) => container.querySelector<HTMLElement>("[data-project-folder-missing]");
  const checkouts = (container: ParentNode) => container.querySelector<HTMLElement>("[data-project-checkouts-card]");
  const button = (parent: ParentNode | null, label: string) =>
    Array.from(parent?.querySelectorAll("button") ?? []).find((b) => b.textContent?.trim() === label);
  async function press(target: HTMLButtonElement | undefined) {
    expect(target).toBeDefined();
    await act(async () => target?.click());
  }

  /** The drill-down of one local project; `answer` replaces the host's reply to a command when it returns one. */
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
          <V1I18n>
            <ProjectsGitSettingsMain projectId="project-demo" onSelectProject={onSelectProject} />
          </V1I18n>
        </HostProvider>,
      );
    });
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
      client.close();
    });
    const sent = (type: ClientFrame["type"]) => fake.received.filter((frame) => frame.type === type);
    return { container, listed, browsed, sent, onSelectProject };
  }

  /** The host's real answers for a folder without a repository: list_worktrees refuses, browse_directory says why. */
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
      await vi.waitFor(() => expect(banner(container)?.textContent).toContain("GOAT can't find this folder."));
      expect(listed).toEqual([ROOT]);
      expect(browsed).toEqual([`${ROOT}/`]);
      expect(container.querySelector("[data-project-general-card]")?.contains(banner(container))).toBe(true);
      expect(checkouts(container)?.textContent).toContain("Missing on disk");
      expect(checkouts(container)?.textContent).not.toContain("not a git repository");

      // The editor opens and the banner's own button leaves, so a second press cannot drop the typed path.
      await press(button(banner(container), "Change folder"));
      const input = container.querySelector<HTMLInputElement>('input[aria-label="Workspace folder path"]')!;
      expect(input.value).toBe(ROOT);
      expect(button(banner(container), "Change folder")).toBeUndefined();
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "/demo/moved");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await press(button(container.querySelector("[data-workspace-root-editor]"), "Save folder"));
      await vi.waitFor(() => expect(banner(container)).toBeNull());
      expect(sent("update_project").at(-1)).toMatchObject({ workspaceRoot: "/demo/moved" });
      await vi.waitFor(() => expect(listed).toEqual([ROOT, "/demo/moved"]));
    },
  );

  it("asks before Remove deletes the project", async () => {
    const { container, sent, onSelectProject } = renderProject(refused(NOT_GIT, gone));
    await vi.waitFor(() => expect(banner(container)).not.toBeNull());
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    await press(button(banner(container), "Remove"));
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining('Remove project "Demo Repo"'));
    expect(sent("delete_project")).toHaveLength(0);
    confirm.mockReturnValue(true);
    await press(button(banner(container), "Remove"));
    await vi.waitFor(() => expect(onSelectProject).toHaveBeenCalledWith(null));
    expect(sent("delete_project")).toHaveLength(1);
  });

  it.each([
    ["the folder exists", () => ({ type: "command_result", reqId: "r", ok: true, value: { directoryBrowse: { parentPath: ROOT, entries: [] } } }) as Answer],
    ["it cannot be read", () => refusal("failed_precondition", "read_directory_failed", "The folder could not be read.")],
    ["the host is too old", () => refusal("unavailable", "not_available", "Not available.")],
    ["the check fails", (): Answer => { throw new Error("connection lost"); }],
  ])("keeps the not-a-repository note when %s", async (_case, browse) => {
    const { container, browsed } = renderProject(refused(NOT_GIT, browse));
    await vi.waitFor(() => expect(checkouts(container)?.textContent).toContain("This workspace folder is not a git repository."));
    expect(browsed).toHaveLength(1);
    expect(banner(container)).toBeNull();
  });

  it("follows a missing main row through Refresh, and leaves a missing linked worktree alone", async () => {
    const inventory = (missing: boolean) => {
      const row = { repository: ROOT, branch: "main", main: true, managed: false, threads: [], dirtyCount: 0, aheadCount: 0, projectId: "project-demo", sizeBytes: null, lastUsedAt: null, cleanup: null };
      const worktrees = [{ ...row, path: ROOT, missing }, { ...row, path: `${ROOT}/linked`, main: false, missing: true }];
      return { type: "command_result", reqId: "r", ok: true, value: { worktreeInventory: { worktrees, snapshots: [], truncated: false } } } as unknown as Answer;
    };
    let missing = false;
    const { container, browsed } = renderProject((body) => (body.type === "list_worktrees" ? inventory(missing) : null));
    await vi.waitFor(() => expect(checkouts(container)?.textContent).toContain("Missing on disk"));
    expect(banner(container)).toBeNull();
    missing = true;
    await press(button(checkouts(container), "Refresh"));
    await vi.waitFor(() => expect(banner(container)).not.toBeNull());
    missing = false;
    await press(button(checkouts(container), "Refresh"));
    await vi.waitFor(() => expect(banner(container)).toBeNull());
    expect(browsed).toHaveLength(0);
  });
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
