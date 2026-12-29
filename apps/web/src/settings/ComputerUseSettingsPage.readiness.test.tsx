// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { deriveComputerUseHelperStatus } from "../host/computerUseViewModel.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";
import { SETTINGS_COMPUTER_USE_PATH } from "./SettingsMode.tsx";
import { SettingsScopeProvider } from "./settingsScope.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BASE_PERMISSIONS: ComputerUsePermissions = {
  platform: "macos",
  state: "ready",
  accessibility: "granted",
  screenRecording: "granted",
  nextStep: null,
  panes: {
    accessibility: {
      url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
      name: "Accessibility",
    },
    screenRecording: {
      url: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
      name: "Screen Recording",
    },
  },
  grantee: {
    name: "GOAT Computer Use",
    bundleId: "si.goat.desktop.nightly.computer-use",
  },
  checkedAt: 1730000000000,
};

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

async function flush(ms = 30): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function makeFakeClient(setup?: (fake: FakeHost) => void): {
  fake: FakeHost;
  client: HostClient;
} {
  const world = demoWorld();
  const fake = new FakeHost(world, { runStepMs: 60_000 });
  setup?.(fake);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => client.close());
  return { fake, client };
}

async function renderWithHost(
  client: HostClient,
  element: ReactElement,
  desktop = true,
  settleMs = 30,
): Promise<{ container: HTMLDivElement; root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop, build: null }}>
        {element}
      </HostProvider>,
    );
    await new Promise((resolve) => setTimeout(resolve, settleMs));
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

describe("ComputerUseSettingsMain readiness, offline, and scope coverage", () => {

  it("shows partial Linux readiness, the installed driver and Linux reveal copy while AT-SPI needs action (#5679)", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "linux", revealInFinder: vi.fn().mockResolvedValue(undefined) },
    });
    const { grantee: _macGrantee, ...noGrantee } = BASE_PERMISSIONS;
    const linuxSession = { displayServer: "x11", session: "ready", atspi: "ready", capture: "ready", input: "ready" } as const;
    const linuxPerms: ComputerUsePermissions = {
      ...noGrantee,
      platform: "linux",
      driverState: "installed",
      diagnosticReason: "AT-SPI did not answer on the session bus",
      linuxSession: { ...linuxSession, atspi: "action_needed", capture: "limited" },
    };

    const partial = await renderWithHost(
      makeFakeClient((f) => f.enableComputerUsePermissionsScene(linuxPerms)).client,
      <ComputerUseSettingsMain />,
    );
    const card = partial.container.querySelector('[data-cua-helper-card=""]')?.textContent ?? "";
    expect(card).toContain("Partly ready");
    expect(card).toContain("Driver installed");
    expect(card).toContain("Some Linux desktop checks below need action or are limited");
    expect(card).toContain("Show in Files activates once the host reports a valid driver path.");
    for (const wrong of ["Helper not detected", "Permissions verified", "Show in Finder", "Waiting for host helper diagnostics"]) {
      expect(card).not.toContain(wrong);
    }
    act(() => partial.root.unmount());

    const { diagnosticReason: _atspiReason, ...readyPerms } = linuxPerms;
    const ready = await renderWithHost(
      makeFakeClient((f) => f.enableComputerUsePermissionsScene({ ...readyPerms, linuxSession })).client,
      <ComputerUseSettingsMain />,
    );
    const readyCard = ready.container.querySelector('[data-cua-helper-card=""]')?.textContent ?? "";
    expect(readyCard).toContain("Ready");
    expect(readyCard).not.toContain("Partly ready");
    expect(readyCard).toContain("Permissions verified; ready for agent turns");
  });
  it("disables Show in Finder when a macOS desktop is connected to a non-macOS host", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", revealInFinder },
    });
    const linuxHostPerms: ComputerUsePermissions = {
      ...BASE_PERMISSIONS,
      platform: "linux",
      helperSource: "installed",
      helperPath: "/opt/goat/computer-use",
      showInFinderPath: "/opt/goat/computer-use",
    };

    const { client } = makeFakeClient((f) => f.enableComputerUsePermissionsScene(linuxHostPerms));
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    const finderBtn = container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(finderBtn).not.toBeNull();
    expect(finderBtn?.disabled).toBe(true);
    act(() => {
      finderBtn!.click();
    });
    expect(revealInFinder).not.toHaveBeenCalled();
  });

  it("distinguishes Helper did not answer from Permission needed without asking the user to re-grant permissions", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: {
        platform: "darwin",
        openSystemSettings: vi.fn().mockResolvedValue(true),
        openPermissionGuide: vi.fn().mockResolvedValue(true),
      },
    });
    const unreachablePerms: ComputerUsePermissions = {
      ...BASE_PERMISSIONS,
      state: "helper_unreachable",
      accessibility: "unknown",
      screenRecording: "unknown",
      diagnosticReason: "Helper IPC timed out after 3000ms.",
      nextStep: "Open Accessibility and turn on GOAT Computer Use.",
    };
    const { client, fake } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene(unreachablePerms),
    );
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    const view = deriveComputerUseHelperStatus(unreachablePerms, { capability: true, enabled: true });
    expect(view.readinessKind).toBe("helper_unreachable");
    expect(view.helperUnreachable).toBe(true);
    expect(view.permissionMissing).toBe(false);
    expect(view.healthLabel).toBe("Helper did not answer");

    expect(container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain(
      "Helper did not answer",
    );
    const unreachableBanner = container.querySelector('[data-cua-helper-unreachable-banner=""]');
    expect(unreachableBanner).not.toBeNull();
    expect(unreachableBanner?.textContent).toContain("do not need to be re-granted");

    // Never prompt to re-grant already-allowed permissions while helper is unreachable.
    expect(container.textContent).not.toContain("Allow both permissions");
    expect(container.querySelector('button[aria-label^="Open guide"]')).toBeNull();
    expect(container.querySelector('button[aria-label^="Open System Settings"]')).toBeNull();

    // Retry button triggers a fresh computer_use_permissions check.
    const beforeChecks = fake.received.filter((f) => f.type === "computer_use_permissions").length;
    const retryBtn = container.querySelector<HTMLButtonElement>('button[data-cua-unreachable-retry=""]');
    expect(retryBtn).not.toBeNull();
    await act(async () => {
      retryBtn!.click();
    });
    await flush(30);
    const afterChecks = fake.received.filter((f) => f.type === "computer_use_permissions").length;
    expect(afterChecks).toBeGreaterThan(beforeChecks);
  });

  it("uses dark/light CSS theme tokens with zero un-tokenized light hex literals", () => {
    const forbiddenNeutralLightHex =
      /#(?:ffffff|fafafa|f7f7f7|f3f3f3|f2f2f3|f0f0f0|ededed|ececec|e8e8e8|e2e2e2|dfdfdf|dadada|d9d9d9|bdbdbd|8f8f8f|5d5d5d|0d0d0d)\b/gi;
    const files = [
      path.resolve(import.meta.dirname, "ComputerUseSettingsPage.tsx"),
      path.resolve(import.meta.dirname, "ComputerUsePlatformReadinessCard.tsx"),
      path.resolve(import.meta.dirname, "ComputerUseCursorSettingsCard.tsx"),
      path.resolve(import.meta.dirname, "ComputerUseAllowedAppsCard.tsx"),
      path.resolve(import.meta.dirname, "PermissionsPage.tsx"),
    ];
    for (const file of files) {
      const cleaned = fs
        .readFileSync(file, "utf8")
        .split("\n")
        .filter((line) => {
          const trimmed = line.trim();
          return !trimmed.startsWith("//") && !trimmed.startsWith("*") && !trimmed.startsWith("/*");
        })
        .join("\n")
        .replace(/var\(--goat2-[^)]+\)/g, "");
      const matches = cleaned.match(forbiddenNeutralLightHex);
      expect(matches, `${path.basename(file)} contains un-tokenized light hexes: ${matches?.join(", ")}`).toBeNull();
    }
  });

  it("surfaces Check failed and Host offline distinctly on permission rows and helper card (DF-507)", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin" },
    });

    // 1. Host offline (capability === null): shows Host offline, never misleading Not allowed.
    const offlineWorld = demoWorld();
    const offlineFake = new FakeHost(offlineWorld, { connect: "never", runStepMs: 60_000 });
    const offlineClient = new HostClient(offlineFake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => offlineClient.close());
    const offlineView = await renderWithHost(offlineClient, <ComputerUseSettingsMain />);
    expect(offlineView.container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Host offline");
    expect(offlineView.container.querySelector('[data-cua-permissions-card=""]')?.textContent).toContain("Host offline");
    expect(offlineView.container.querySelector('[data-cua-permissions-card=""]')?.textContent).not.toContain("Not allowed");

    // 2. Permissions command fails -> shows Check failed distinctly on helper and permission rows.
    const { client } = makeFakeClient((f) => f.enableComputerUsePermissionsScene(BASE_PERMISSIONS));
    const realCommand = client.command.bind(client);
    vi.spyOn(client, "command").mockImplementation((body, reqId) => {
      if (body.type === "computer_use_permissions") {
        return Promise.resolve({
          type: "command_result",
          reqId: "perm-fail",
          ok: false,
          error: { code: "internal", reason: "unavailable", message: "Helper crashed", retryable: true },
        });
      }
      return realCommand(body, reqId);
    });
    const failedView = await renderWithHost(client, <ComputerUseSettingsMain />);
    expect(failedView.container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Check failed");
    expect(failedView.container.querySelector('[data-cua-permissions-card=""]')?.textContent).toContain("Check failed");
    expect(failedView.container.querySelector('[data-cua-permissions-card=""]')?.textContent).not.toContain("Not allowed");
  });

  it("lifts the 12-thread cap in Allowed Apps and shows All environments local guidance (DF-508)", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin" },
    });

    // Create 15 local threads where the 15th (oldest) has an Always-allow grant "Blender".
    const world = demoWorld();
    const templateEntry = Object.values(world.threads)[0]!;
    world.threads = {};
    const appsByThread: Record<string, string[]> = {};
    for (let i = 1; i <= 15; i += 1) {
      const id = `thread-${String(i).padStart(2, "0")}`;
      // thread-01 is newest (2026-12-15), thread-15 is oldest (2026-12-01).
      const day = String(16 - i).padStart(2, "0");
      world.threads[id] = {
        ...templateEntry,
        card: {
          ...templateEntry.card,
          id,
          title: `Conversation ${i}`,
          updatedAt: `2026-12-${day}T00:00:00.000Z`,
          archivedAt: null,
        },
        lines: [],
      };
      if (i === 15) appsByThread[id] = ["Blender"];
    }
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUsePermissionsScene(BASE_PERMISSIONS);
    fake.enableComputerUseAppsScene(appsByThread);
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());

    // Spy remote settings + fleet snapshot so SettingsScopeProvider resolves "All environments" with local Mac + remote Linux.
    vi.spyOn(client, "hasRemoteSettingsCapability").mockReturnValue(true);
    vi.spyOn(client, "watchRemoteSettingsCapability").mockImplementation((cb) => {
      cb(true);
      return () => {};
    });
    const fleetMock = (cb: (feed: never) => void) => {
      cb({
        snapshot: {
          generatedAt: "2026-12-06T00:00:00Z",
          localNodeId: "local-mac",
          summary: { total: 2, online: 2, offline: 0, running: 0, needsYou: 0, alerts: 0 },
          machines: [
            {
              status: {
                machine: { nodeId: "local-mac", name: "Mac Studio" },
                state: "online",
                isLocal: true,
              },
              work: { runningCount: 0, needsYouCount: 0, agents: [] },
              alerts: [],
            },
            {
              status: {
                machine: { nodeId: "remote-linux", name: "Linux Box" },
                state: "online",
                isLocal: false,
              },
              work: { runningCount: 0, needsYouCount: 0, agents: [] },
              alerts: [],
            },
          ],
          relay: null,
        } as never,
        unavailable: null,
      } as never);
      return () => {};
    };
    vi.spyOn(client, "watchFleet").mockImplementation(fleetMock as never);
    vi.spyOn(client, "watchFleetSummary").mockImplementation(fleetMock as never);

    const { container } = await renderWithHost(
      client,
      <SettingsScopeProvider
        pathname={SETTINGS_COMPUTER_USE_PATH}
        selectedMachineId={null}
        onSelectMachine={() => {}}
      >
        <ComputerUseSettingsMain />
      </SettingsScopeProvider>,
      true,
      80,
    );

    // 1. Thread #15 (past the old 12-thread cap) is scanned and displayed without any overflow dropdown.
    expect(container.querySelector('[data-cua-allowed-apps=""]')?.textContent).toContain("Blender");
    expect(container.querySelector('[data-cua-allowed-apps=""] select')).toBeNull();

    // 2. "All environments" local guidance clearly names the local machine for Helper/Permissions/Allowed Apps.
    const guidance = container.querySelector('[data-cua-all-envs-local-guidance=""]');
    expect(guidance).not.toBeNull();
    expect(guidance?.textContent).toContain("All environments");
    expect(guidance?.textContent).toContain("Mac Studio");
    const allowedLocalNote = container.querySelector('[data-cua-allowed-apps-local-note=""]');
    expect(allowedLocalNote?.textContent).toContain("Mac Studio");
  });
});

describe("ComputerUseSettingsMain copy failures", () => {
  it.each([
    ["refused", { writeText: () => Promise.reject(new Error("denied")) }],
    ["missing", undefined],
  ])("says so under the checklist when the clipboard is %s, until a copy works", async (_case, clipboard) => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: clipboard });
    cleanups.push(() => Reflect.deleteProperty(navigator, "clipboard"));
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "linux" } });
    const { grantee: _macGrantee, ...noGrantee } = BASE_PERMISSIONS;
    const permissions: ComputerUsePermissions = {
      ...noGrantee,
      platform: "linux",
      driverState: "installed",
      linuxSession: { displayServer: "x11", session: "ready", atspi: "action_needed", capture: "ready", input: "ready" },
    };
    const { container } = await renderWithHost(
      makeFakeClient((f) => f.enableComputerUsePermissionsScene(permissions)).client,
      <ComputerUseSettingsMain />,
    );
    const copy = async () => {
      const button = container.querySelector<HTMLButtonElement>("[data-cua-copy-command]");
      expect(button).not.toBeNull();
      await act(async () => button?.click());
    };
    await copy();
    const alert = container.querySelector('#computer-use-permissions [data-cua-copy-failed][role="alert"]');
    expect(alert?.textContent).toBe("Could not copy. Select the command and copy it yourself.");

    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: () => Promise.resolve() } });
    await copy();
    expect(container.querySelector("[data-cua-copy-failed]")).toBeNull();
    expect(container.querySelector("[data-cua-copy-command]")?.textContent).toBe("Copied");
  });

  it("says so in the setup dialog too, over an earlier prompt error, and forgets it when the dialog closes", async () => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: () => Promise.reject(new Error("denied")) } });
    cleanups.push(() => Reflect.deleteProperty(navigator, "clipboard"));
    const requestComputerUsePermission = vi.fn(async () => ({
      outcome: "requested",
      bundleId: "si.goat.desktop.nightly.computer-use",
      helperPath: "/Applications/GOAT Computer Use.app",
      accessibility: false,
      screenRecording: true,
      otherCopies: [],
    }));
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", requestComputerUsePermission, openSystemSettings: vi.fn().mockResolvedValue(false) },
    });
    const { container } = await renderWithHost(
      makeFakeClient((f) => f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: true, state: "permission_missing", accessibility: "missing" })).client,
      <ComputerUseSettingsMain />,
    );
    const press = async (label: string, within: ParentNode = document) => {
      const button = [...within.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label);
      expect(button, label).toBeDefined();
      await act(async () => button?.click());
      await flush();
    };
    const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');
    const alerts = () => [...(dialog()?.querySelectorAll('[role="alert"]') ?? [])].map((el) => el.textContent);
    await press("Set up Computer Use", container);
    await press("Allow", dialog() ?? document);
    expect(alerts()).toHaveLength(1);
    const promptError = alerts()[0];
    await press("Copy", dialog() ?? document);
    expect(alerts()).toEqual(["Could not copy. Select the command and copy it yourself."]);
    expect(container.querySelector("[data-cua-copy-failed]")).toBeNull();
    // Another Allow is a new attempt: its own outcome shows again.
    await press("Allow", dialog() ?? document);
    expect(alerts()).toEqual([promptError]);
    await press("Copy", dialog() ?? document);
    await press("Later", dialog() ?? document);
    await press("Set up Computer Use", container);
    expect(alerts()).toEqual([promptError]);
  });
});
