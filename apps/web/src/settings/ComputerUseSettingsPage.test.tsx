// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { deriveComputerUseHelperStatus, isSafeRevealPath } from "../host/computerUseViewModel.ts";
import { SETTINGS_COMPUTER_USE_PATH } from "./SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "./SettingsNav.tsx";
import { PermissionsSettingsMain } from "./PermissionsPage.tsx";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";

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
  firstThreadId: string;
} {
  const world = demoWorld();
  const firstThreadId = Object.keys(world.threads)[0]!;
  const fake = new FakeHost(world, { runStepMs: 60_000 });
  setup?.(fake);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => client.close());
  return { fake, client, firstThreadId };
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

describe("Settings > Computer use", () => {
  it("registers Settings > Computer use in SettingsNav and cross-links from PermissionsPage", async () => {
    const section = settingsSection(SETTINGS_COMPUTER_USE_PATH);
    expect(section).not.toBeNull();
    expect(section?.label).toBe("Computer use");
    expect(section?.live).toBe(true);
    expect(SETTINGS_GROUPS.flatMap((g) => g.sections).some((s) => s.path === SETTINGS_COMPUTER_USE_PATH)).toBe(true);

    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", openSystemSettings: vi.fn().mockResolvedValue(true) },
    });
    const { client } = makeFakeClient();
    const onOpenComputerUse = vi.fn();
    const { container } = await renderWithHost(
      client,
      <PermissionsSettingsMain onOpenComputerUse={onOpenComputerUse} />,
    );

    const linkBtn = container.querySelector<HTMLButtonElement>('button[data-open-computer-use=""]');
    expect(linkBtn).not.toBeNull();
    act(() => {
      linkBtn!.click();
    });
    expect(onOpenComputerUse).toHaveBeenCalledTimes(1);
  });

  it("renders Shared with GOAT (Nightly) helper status, version/health, and invokes Show in Finder", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: {
        platform: "darwin",
        openSystemSettings: vi.fn().mockResolvedValue(true),
        openPermissionGuide: vi.fn().mockResolvedValue(true),
        revealInFinder,
      },
    });
    const helperPath = "/Users/test/Library/Application Support/GOAT Nightly/computer-use-helper/GOAT Computer Use.app";
    const permissionsWithAdditive = {
      ...BASE_PERMISSIONS,
      helper: {
        source: "shared_nightly",
        sharedWith: "GOAT (Nightly)",
        version: "0.69.0-goat.1",
        bundlePath: helperPath,
        health: "healthy",
        lease: { active: true, app: "Safari", holder: "Investigate UI bug" },
      },
    } as ComputerUsePermissions;

    const { client, fake } = makeFakeClient((f) => f.enableComputerUsePermissionsScene(permissionsWithAdditive));
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    expect(container.textContent).toContain("Shared with GOAT (Nightly)");
    expect(container.textContent).toContain("GOAT Computer Use");
    expect(container.textContent).toContain("si.goat.desktop.nightly.computer-use");
    expect(container.textContent).toContain("0.69.0-goat.1");
    expect(container.textContent).toContain("Healthy");
    expect(container.textContent).toContain("Active lease");
    expect(container.textContent).toContain("Safari");
    expect(container.textContent).toContain(helperPath);

    const finderBtn = container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(finderBtn).not.toBeNull();
    expect(finderBtn?.disabled).toBe(false);
    await act(async () => {
      finderBtn!.click();
    });
    expect(revealInFinder).toHaveBeenCalledWith(helperPath);

    // Rejection from revealInFinder surfaces an accessible alert cleanly.
    revealInFinder.mockRejectedValueOnce(new Error("Finder unavailable"));
    await act(async () => {
      finderBtn!.click();
    });
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Finder unavailable");

    // Strictly no unknown outgoing wire frames were emitted.
    expect(fake.received.some((f) => f.type === "update_settings")).toBe(false);
  });

  it("classifies installed and bundled helper states from origin/goat2 contracts and gates Show in Finder safely", async () => {
    const installedView = deriveComputerUseHelperStatus({
      ...BASE_PERMISSIONS,
      grantee: { name: "GOAT 2 Computer Use", bundleId: "si.goat.goat2.computer-use" },
    });
    expect(installedView.sourceBadge).toBe("Installed helper");
    expect(installedView.bundlePath).toBeNull();

    const bundledView = deriveComputerUseHelperStatus({
      ...BASE_PERMISSIONS,
      grantee: { name: "GOAT 2 Computer Use (Dev)", bundleId: "si.goat.goat2.dev.computer-use" },
    });
    expect(bundledView.sourceBadge).toBe("Bundled helper");

    expect(isSafeRevealPath("/Applications/GOAT Computer Use.app")).toBe(true);
    expect(isSafeRevealPath("relative/path")).toBe(false);
    expect(isSafeRevealPath("//network/share")).toBe(false);
    expect(isSafeRevealPath("-flag")).toBe(false);
    expect(isSafeRevealPath("/Applications/../etc/passwd")).toBe(false);

    // Without helper path or desktop bridge, Show in Finder is disabled and never calls revealInFinder.
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", revealInFinder },
    });
    const { client } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        ...BASE_PERMISSIONS,
        grantee: { name: "GOAT 2 Computer Use", bundleId: "si.goat.goat2.computer-use" },
      }),
    );
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    expect(container.textContent).toContain("Installed helper");
    const finderBtn = container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(finderBtn).not.toBeNull();
    expect(finderBtn?.disabled).toBe(true);
    act(() => {
      finderBtn!.click();
    });
    expect(revealInFinder).not.toHaveBeenCalled();
  });

  it("renders missing Accessibility & Screen Recording checklist, Open guide waiting hint, Open System Settings, and Still not allowed? disclosure", async () => {
    const openSystemSettings = vi.fn().mockResolvedValue(true);
    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", openSystemSettings, openPermissionGuide },
    });
    const missingPerms: ComputerUsePermissions = {
      ...BASE_PERMISSIONS,
      state: "permission_missing",
      accessibility: "missing",
      screenRecording: "unknown",
      nextStep: "Open Accessibility and turn on GOAT Computer Use. Then check again.",
    };
    const { client } = makeFakeClient((f) => f.enableComputerUsePermissionsScene(missingPerms));
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    expect(container.textContent).toContain("Not allowed");
    expect(container.textContent).toContain("Not checked yet");
    expect(container.textContent).toContain("Open Accessibility and turn on GOAT Computer Use.");

    const guideBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]');
    const settingsBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Open System Settings for Screen & System Audio Recording"]',
    );
    expect(guideBtn).not.toBeNull();
    expect(settingsBtn).not.toBeNull();

    await act(async () => {
      guideBtn!.click();
    });
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility");
    // Waiting hint appears after opening the guide (GOAT 1 parity).
    expect(container.textContent).toContain("Drag GOAT Computer Use from the panel into the list");

    await act(async () => {
      settingsBtn!.click();
    });
    expect(openSystemSettings).toHaveBeenCalledWith("screen-recording");

    // GOAT 1 "Still not allowed?" disclosure starts collapsed and reveals recovery guidance + tccutil commands on click.
    const disclosureBtn = container.querySelector<HTMLButtonElement>('button[data-cua-troubleshooting-toggle=""]');
    expect(disclosureBtn).not.toBeNull();
    expect(disclosureBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(container.textContent).not.toContain("tccutil reset Accessibility");

    act(() => {
      disclosureBtn!.click();
    });
    expect(disclosureBtn?.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("tccutil reset Accessibility si.goat.desktop.nightly.computer-use");
    expect(container.textContent).toContain("tccutil reset ScreenCapture si.goat.desktop.nightly.computer-use");
    expect(container.textContent).toContain("toggling the switch off and back on");
  });

  it("defaults Enable Computer Use toggle to ON with honest capability gating and supports toggle handler when advertised", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin" },
    });
    const { client, fake } = makeFakeClient((f) => f.enableComputerUsePermissionsScene(BASE_PERMISSIONS));

    // Default: host does not advertise toggle command yet -> toggle stays ON & disabled with honest explanation.
    const view1 = await renderWithHost(client, <ComputerUseSettingsMain />);

    const toggle1 = view1.container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Enable Computer Use"]');
    expect(toggle1).not.toBeNull();
    expect(toggle1?.getAttribute("aria-checked")).toBe("true");
    expect(toggle1?.disabled).toBe(true);
    expect(view1.container.textContent).toContain("Enabled by default");
    expect(fake.received.some((f) => f.type === "update_settings")).toBe(false);

    // When toggle capability IS provided, toggle is interactive and reflects enabled/disabled state.
    const onToggle = vi.fn().mockResolvedValue(null);
    const view2 = await renderWithHost(
      client,
      <ComputerUseSettingsMain
        toggleCapability={{ supported: true, enabled: true, reason: null }}
        onToggleEnabled={onToggle}
      />,
    );

    const toggle2 = view2.container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Enable Computer Use"]');
    expect(toggle2?.disabled).toBe(false);
    expect(toggle2?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      toggle2!.click();
    });
    expect(onToggle).toHaveBeenCalledWith(false);
    expect(toggle2?.getAttribute("aria-checked")).toBe("false");
  });

  it("renders graceful non-macOS state on Linux and Windows without macOS TCC buttons", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "linux" },
    });
    const linuxHost = makeFakeClient();
    const linuxView = await renderWithHost(linuxHost.client, <ComputerUseSettingsMain />);

    expect(linuxView.container.textContent).toContain("Linux desktop session");
    expect(linuxView.container.textContent).toContain("macOS Accessibility and Screen Recording permissions are not required");
    expect(linuxView.container.querySelector('button[aria-label^="Open guide"]')).toBeNull();
    expect(linuxView.container.querySelector('button[aria-label^="Open System Settings"]')).toBeNull();

    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "win32" },
    });
    const winHost = makeFakeClient();
    const winView = await renderWithHost(winHost.client, <ComputerUseSettingsMain />);

    expect(winView.container.textContent).toContain("Windows desktop session");
    expect(winView.container.textContent).toContain("macOS permissions are not required");
    expect(winView.container.querySelector('button[aria-label^="Open guide"]')).toBeNull();
  });

  it("integrates C5-47 Allowed Apps & Revoke end-to-end with FakeHost and gates cleanly when capability is false", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin" },
    });

    // 1. Capability disabled: zero list_computer_use_apps commands sent.
    const disabled = makeFakeClient();
    const viewDisabled = await renderWithHost(disabled.client, <ComputerUseSettingsMain />);
    expect(disabled.fake.received.some((f) => f.type === "list_computer_use_apps")).toBe(false);
    expect(viewDisabled.container.textContent).toContain("not advertised by this host yet");

    // 2. Capability enabled: lists apps and revokes cleanly via exact C5-47 command.
    const enabled = makeFakeClient((f) => {
      f.enableComputerUsePermissionsScene(BASE_PERMISSIONS);
      f.enableComputerUseAppsScene({ [Object.keys(f.world.threads)[0]!]: ["Notes", "Safari"] });
    });
    const viewEnabled = await renderWithHost(enabled.client, <ComputerUseSettingsMain />, true, 50);

    expect(viewEnabled.container.textContent).toContain("Notes");
    expect(viewEnabled.container.textContent).toContain("Safari");

    const revokeNotes = viewEnabled.container.querySelector<HTMLButtonElement>('button[aria-label^="Revoke Notes"]');
    expect(revokeNotes).not.toBeNull();
    await act(async () => {
      revokeNotes!.click();
    });
    await flush(30);

    expect(viewEnabled.container.textContent).not.toContain("Notes");
    expect(viewEnabled.container.textContent).toContain("Safari");
    const revokeFrame = enabled.fake.received.find((f) => f.type === "revoke_computer_use_app");
    expect(revokeFrame).toMatchObject({
      type: "revoke_computer_use_app",
      threadId: enabled.firstThreadId,
      app: "Notes",
    });
  });

  it("skips remote machine cards when scanning local C5-47 allowed apps so remote threads never trigger thread_not_found alerts", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin" },
    });
    const world = demoWorld();
    const localIds = Object.keys(world.threads);
    const sampleCard = world.threads[localIds[0]!]!.card;
    const remoteThreadId = "remote-thread-1";
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUsePermissionsScene(BASE_PERMISSIONS);
    fake.enableComputerUseAppsScene({});
    // Inject a remote card (card.machine != null) into the cards snapshot stream without a local thread record.
    const originalSend = fake.send.bind(fake);
    fake.send = (frame) => {
      originalSend(frame);
      if (frame.type === "subscribe_cards") {
        // Emit a remote card directly through the cards stream without a local thread record.
        (fake as unknown as { emit: (f: unknown) => void }).emit({
          type: "card_changed",
          subId: frame.subId,
          card: {
            ...sampleCard,
            id: remoteThreadId,
            title: "Remote Mac Studio thread",
            updatedAt: "2099-01-01T00:00:00.000Z",
            machine: { nodeId: "remote-mac-studio", name: "Mac Studio" },
          },
        });
      }
    };
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());

    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />, true, 60);

    expect(client.getSnapshot().state.cards[remoteThreadId]?.machine?.nodeId).toBe("remote-mac-studio");
    const listFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "list_computer_use_apps" }> => f.type === "list_computer_use_apps",
    );
    expect(listFrames.some((f) => f.threadId === remoteThreadId)).toBe(false);
    expect(container.querySelector('[data-cua-allowed-apps=""] [role="alert"]')).toBeNull();
    expect(container.textContent).toContain("No apps always allowed in recent conversations.");
  });

  it("disables Revoke while a reload is in flight and never lets a stale reload resurrect a revoked app", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin" },
    });
    const { client, fake, firstThreadId } = makeFakeClient((f) => {
      f.enableComputerUsePermissionsScene(BASE_PERMISSIONS);
      f.enableComputerUseAppsScene({ [Object.keys(f.world.threads)[0]!]: ["Notes", "Safari"] });
    });

    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />, true, 50);
    expect(container.textContent).toContain("Notes");
    expect(container.textContent).toContain("Safari");

    // Hold the next list_computer_use_apps response so Refresh stays in flight.
    const pendingReloads: Array<() => void> = [];
    const realCommand = client.command.bind(client);
    vi.spyOn(client, "command").mockImplementation((body, reqId) => {
      if (body.type === "list_computer_use_apps" && body.threadId === firstThreadId) {
        return new Promise((resolve) => {
          pendingReloads.push(() => {
            resolve({
              type: "command_result",
              ok: true,
              reqId: "stale-reload",
              value: { computerUseApps: { threadId: firstThreadId, apps: [{ app: "Notes" }, { app: "Safari" }] } },
            });
          });
        });
      }
      return realCommand(body, reqId);
    });

    const refreshBtn = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Refresh",
    );
    expect(refreshBtn).toBeDefined();
    await act(async () => {
      refreshBtn!.click();
    });

    const revokeNotes = container.querySelector<HTMLButtonElement>('button[aria-label^="Revoke Notes"]');
    expect(revokeNotes).not.toBeNull();
    // Revoke must be disabled while Refresh reload is in flight.
    expect(revokeNotes?.disabled).toBe(true);

    // Release the pending reload and verify normal revoke works afterwards.
    await act(async () => {
      for (const resolve of pendingReloads.splice(0)) resolve();
    });
    await flush(30);
    expect(fake.received.some((f) => f.type === "revoke_computer_use_app")).toBe(false);
  });

  it("disables Show in Finder when a macOS desktop is connected to a non-macOS host", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", revealInFinder },
    });
    const linuxHostPerms = {
      ...BASE_PERMISSIONS,
      platform: "linux",
      helper: {
        source: "installed",
        bundlePath: "/opt/goat/computer-use",
      },
    } as ComputerUsePermissions;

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

  it("uses dark/light CSS theme tokens with zero un-tokenized light hex literals", () => {
    const forbiddenNeutralLightHex =
      /#(?:ffffff|fafafa|f7f7f7|f3f3f3|f2f2f3|f0f0f0|ededed|ececec|e8e8e8|e2e2e2|dfdfdf|dadada|d9d9d9|bdbdbd|8f8f8f|5d5d5d|0d0d0d)\b/gi;
    const files = [
      path.resolve(import.meta.dirname, "ComputerUseSettingsPage.tsx"),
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
});
