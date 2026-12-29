// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import "../i18n/groups/settings.ts";
import { V1I18n } from "../surfaces.ts";
import { ProjectsGitSettingsMain } from "./ProjectsGitSettingsPage.tsx";
import {
  resolveSettingsMachineScope,
  SETTINGS_SINGLE_ENVIRONMENT_PATHS,
  type SettingsScopeMachine,
} from "./settingsScope.tsx";
import { SettingsMachineScopeContext, type SettingsMachineScopeContextValue } from "./settingsScopeContext.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

const MACHINES: readonly SettingsScopeMachine[] = [
  { nodeId: MAC_A.nodeId, name: MAC_A.name, ref: MAC_A, isLocal: true, online: true, state: "online" },
  { nodeId: MAC_B.nodeId, name: MAC_B.name, ref: MAC_B, isLocal: false, online: true, state: "online" },
];

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("Settings single-environment scope & Projects & Git copy (#12)", () => {
  it("includes /settings/skills-mcp and /settings/projects-git in SETTINGS_SINGLE_ENVIRONMENT_PATHS and resolves them to a single environment", () => {
    expect(SETTINGS_SINGLE_ENVIRONMENT_PATHS.has("/settings/skills-mcp")).toBe(true);
    expect(SETTINGS_SINGLE_ENVIRONMENT_PATHS.has("/settings/projects-git")).toBe(true);

    for (const pathname of ["/settings/skills-mcp", "/settings/projects-git"]) {
      const resolved = resolveSettingsMachineScope({
        pathname,
        selectedMachineId: null,
        machines: MACHINES,
        fleetLoaded: true,
        remoteSettingsSupported: true,
      });
      expect(resolved.singleEnvironment, pathname).toBe(true);
      expect(resolved.visible, pathname).toBe(true);
      expect(resolved.scope.kind, pathname).toBe("environment");
      if (resolved.scope.kind === "environment") {
        expect(resolved.scope.isLocal, pathname).toBe(true);
      }
    }
  });

  it("shows accurate Projects & Git copy (never Computer Use levels copy) if rendered under an 'all' scope", () => {
    const fakeClient = {
      getSnapshot: () => ({ connection: "open", state: { cards: {}, providers: [], projects: [], bots: {} } }),
      subscribe: () => () => {},
      setDocumentHidden: () => {},
      watchProjects: () => () => {},
      watchSettings: () => () => {},
      command: vi.fn(async () => ({ type: "command_result", reqId: "r1", ok: true, value: { forgeProviders: [] } })),
      forgeProviders: vi.fn(async () => ({ type: "command_result", reqId: "r2", ok: true, value: { forgeProviders: [] } })),
      forgeGithubApp: vi.fn(async () => ({ type: "command_result", reqId: "r3", ok: true, value: { forgeGithubApp: { hosts: [] } } })),
    } as unknown as HostClient;

    const allScopeCtx: SettingsMachineScopeContextValue = {
      pathname: "/settings/projects-git",
      visible: true,
      remoteSettingsSupported: true,
      singleEnvironment: false,
      deviceOnly: false,
      machines: MACHINES,
      selectedMachineId: null,
      scope: {
        kind: "all",
        label: "All environments",
        machines: MACHINES,
        onlineMachines: MACHINES,
        localMachine: MACHINES[0]!,
      },
      selectMachine: () => {},
    };

    act(() => {
      root.render(
        <V1I18n>
          <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
            <SettingsMachineScopeContext.Provider value={allScopeCtx}>
              <ProjectsGitSettingsMain projectId={null} onSelectProject={() => {}} />
            </SettingsMachineScopeContext.Provider>
          </HostProvider>
        </V1I18n>,
      );
    });

    const alert = container.querySelector('[role="alert"]');
    expect(alert).not.toBeNull();
    expect(alert?.textContent).not.toContain("levels");
    expect(alert?.textContent?.toLowerCase()).toContain("project");
  });
});
