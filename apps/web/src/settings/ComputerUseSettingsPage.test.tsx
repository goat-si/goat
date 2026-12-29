// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { memoryStorage } from "../host/outbox.ts";
import {
  deriveComputerUseHelperStatus,
  isSafeRevealPath,
  resolvePermissionGuideTarget,
} from "../host/computerUseViewModel.ts";
import { SETTINGS_COMPUTER_USE_PATH } from "./SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "./SettingsNav.tsx";
import { PermissionsSettingsMain } from "./PermissionsPage.tsx";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";
import { ComputerUseRemoteNoticeCard } from "./ComputerUseRemoteNoticeCard.tsx";
import { threadKey } from "../host/threadIdentity.ts";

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

const setDesktop = (value: Record<string, unknown>) =>
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value });

const setClipboard = (writeText = vi.fn().mockResolvedValue(undefined)) => {
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  return writeText;
};

const clickAsync = async (el: HTMLElement | null) => {
  expect(el).not.toBeNull();
  await act(async () => el!.click());
};

const clickSync = (el: HTMLElement | null) => {
  expect(el).not.toBeNull();
  act(() => el!.click());
};

const switchByLabel = (root: ParentNode, label: string) =>
  root.querySelector<HTMLButtonElement>(`button[role="switch"][aria-label="${label}"]`);

describe("Settings > Computer use", () => {
  it("switches the page, its Allowed apps card and the remote notice to the ko catalog while mounted", async () => {
    setDesktop({ platform: "darwin" });
    const { client } = makeFakeClient();
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);
    const remote = await renderWithHost(client, <ComputerUseRemoteNoticeCard targetLabel="mac-mini" />);
    expect(container.querySelector("h1")?.textContent).toBe("Computer use");
    try {
      await act(async () => { setWebLocaleForTest("ko"); await loadWebLocale("ko"); });
      expect(container.querySelector("h1")?.textContent).toBe("컴퓨터 조작");
      expect(container.querySelector('section[aria-label="컴퓨터 조작 켜기"]')).not.toBeNull();
      expect(container.querySelector("section[data-cua-allowed-apps] h2")?.textContent).toBe("허용된 앱");
      expect(remote.container.textContent).toContain("헬퍼 진단, OS 권한, 스레드별 허용된 앱은 mac-mini에서 직접 관리해요.");
    } finally {
      await act(async () => setWebLocaleForTest(null));
    }
  });

  it("registers Settings > Computer use in SettingsNav and cross-links from PermissionsPage", async () => {
    const section = settingsSection(SETTINGS_COMPUTER_USE_PATH);
    expect(section).toMatchObject({ label: "Computer use", live: true });
    expect(SETTINGS_GROUPS.flatMap((g) => g.sections).some((s) => s.path === SETTINGS_COMPUTER_USE_PATH)).toBe(true);

    setDesktop({ platform: "darwin", openSystemSettings: vi.fn().mockResolvedValue(true) });
    const { client } = makeFakeClient();
    const onOpenComputerUse = vi.fn();
    const { container } = await renderWithHost(client, <PermissionsSettingsMain onOpenComputerUse={onOpenComputerUse} />);
    clickSync(container.querySelector<HTMLButtonElement>('button[data-open-computer-use=""]'));
    expect(onOpenComputerUse).toHaveBeenCalledTimes(1);
  });

  it("renders shared helperSource with zero-regrant badge, helperPath, showInFinderPath, Copy path, and Show in Finder", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    const writeText = setClipboard();
    setDesktop({ platform: "darwin", openSystemSettings: vi.fn().mockResolvedValue(true), openPermissionGuide: vi.fn().mockResolvedValue(true), revealInFinder });
    const helperPath = "/Users/test/.goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app";
    const { client, fake } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: true, helperSource: "shared_goat1_nightly", helperPath, showInFinderPath: helperPath, needsRestart: false }),
    );
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    expect(container.querySelector('[data-cua-helper-source="shared_goat1_nightly"]')?.textContent).toBe("Shared helper (Nightly)");
    expect(container.querySelector('[data-cua-zero-regrant=""]')?.textContent).toBe("Zero re-grant");
    expect(container.textContent).toContain("GOAT Computer Use");

    const detailsToggle = container.querySelector<HTMLButtonElement>('button[data-cua-helper-details-toggle=""]');
    expect(detailsToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector('[data-cua-helper-path=""]')).toBeNull();
    clickSync(detailsToggle);
    expect(detailsToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("si.goat.desktop.nightly.computer-use");
    expect(container.querySelector('[data-cua-helper-path=""]')?.textContent).toBe(helperPath);
    clickSync(detailsToggle);
    expect(detailsToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector('[data-cua-helper-path=""]')).toBeNull();
    expect(container.querySelector('[data-cua-restart-banner=""]')).toBeNull();
    expect(container.querySelector('[data-cua-diagnostic-banner=""]')).toBeNull();

    const copyBtn = container.querySelector<HTMLButtonElement>('button[data-helper-copy-path=""]');
    await clickAsync(copyBtn);
    expect(writeText).toHaveBeenCalledWith(helperPath);
    expect(copyBtn?.textContent).toBe("Copied");

    const finderBtn = container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(finderBtn?.disabled).toBe(false);
    await clickAsync(finderBtn);
    expect(revealInFinder).toHaveBeenCalledWith(helperPath);

    revealInFinder.mockRejectedValueOnce(new Error("Finder unavailable"));
    await clickAsync(finderBtn);
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Finder unavailable");
    expect(fake.received.some((f) => f.type === "update_settings")).toBe(false);
  });

  it("renders direct-app showInFinderPath, needsRestart banner, and diagnosticReason cleanly", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    setDesktop({ platform: "darwin", openSystemSettings: vi.fn().mockResolvedValue(true), openPermissionGuide: vi.fn().mockResolvedValue(true), revealInFinder });
    const appPath = "/Applications/GOAT 2 (Dev).app";
    const diagnostic = "Shared helper signature mismatch; fell back to direct app mode after installer rollback.";
    const { client } = makeFakeClient((f) =>
      f.updateComputerUsePermissionsScene({
        state: "permission_missing", accessibility: "granted", screenRecording: "missing",
        grantee: { name: "GOAT 2 (Dev)", bundleId: "si.goat.goat2.dev" },
        showInFinderPath: appPath, needsRestart: true, diagnosticReason: diagnostic,
        nextStep: "Open System Settings > Privacy & Security > Screen & System Audio Recording and turn on GOAT 2 (Dev).",
      }),
    );
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    expect(container.querySelector('[data-cua-helper-source="app"]')?.textContent).toBe("Host app");
    expect(container.querySelector('[data-cua-zero-regrant=""]')).toBeNull();
    expect(container.querySelector('[data-cua-helper-path=""]')).toBeNull();
    expect(container.querySelector('[data-cua-finder-path=""]')?.textContent).toBe(appPath);

    const restartText = container.querySelector('[data-cua-restart-banner=""]')?.textContent;
    expect(restartText).toContain("Restart required to apply permissions");
    expect(restartText).toContain("quit and reopen GOAT 2 (Dev)");
    const diagText = container.querySelector('[data-cua-diagnostic-banner=""]')?.textContent;
    expect(diagText).toContain("Helper diagnostic");
    expect(diagText).toContain(diagnostic);

    const finderBtn = container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(finderBtn?.disabled).toBe(false);
    await clickAsync(finderBtn);
    expect(revealInFinder).toHaveBeenCalledWith(appPath);
  });

  it("classifies all contract helperSource literals cleanly and gates Show in Finder safely", async () => {
    const sharedPath = "/Users/test/.goat/desktop/userdata/computer-use-helper/GOAT Computer Use.app";
    for (const [perms, expected] of [
      [{ ...BASE_PERMISSIONS, helperSource: "shared_goat1" as const, helperPath: sharedPath }, { source: "shared_goat1", sourceBadge: "Shared helper", isSharedGoat1: true, isSharedHelper: true, showInFinderPath: sharedPath }],
      [{ ...BASE_PERMISSIONS, helperSource: "installed" as const, grantee: { name: "GOAT 2 Computer Use", bundleId: "si.goat.goat2.computer-use" } }, { source: "installed", sourceBadge: "Installed helper", isSharedGoat1: false, helperPath: null, showInFinderPath: null }],
      [{ ...BASE_PERMISSIONS, helperSource: "bundled" as const, grantee: { name: "GOAT 2 Computer Use (Dev)", bundleId: "si.goat.goat2.dev.computer-use" } }, { source: "bundled", sourceBadge: "Bundled helper", isSharedGoat1: false }],
      [{ ...BASE_PERMISSIONS, grantee: { name: "GOAT 2 Computer Use (Nightly)", bundleId: "si.goat.goat2.nightly.computer-use" } }, { source: "installed", isSharedGoat1: false }],
    ] as const) {
      expect(deriveComputerUseHelperStatus(perms)).toMatchObject(expected);
    }

    for (const [path, safe] of [
      ["/Applications/GOAT Computer Use.app", true],
      ["relative/path", false],
      ["//network/share", false],
      ["-flag", false],
      ["/Applications/../etc/passwd", false],
    ] as const) {
      expect(isSafeRevealPath(path)).toBe(safe);
    }

    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    setDesktop({ platform: "darwin", revealInFinder });
    const { client } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, helperSource: "installed", grantee: { name: "GOAT 2 Computer Use", bundleId: "si.goat.goat2.computer-use" } }),
    );
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);
    expect(container.textContent).toContain("Installed helper");
    const finderBtn = container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(finderBtn?.disabled).toBe(true);
    clickSync(finderBtn);
    expect(revealInFinder).not.toHaveBeenCalled();
  });

  it("renders missing Accessibility & Screen Recording checklist, Open guide waiting hint, Open System Settings, and Still not allowed? disclosure", async () => {
    const openSystemSettings = vi.fn().mockResolvedValue(true);
    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    setDesktop({ platform: "darwin", openSystemSettings, openPermissionGuide });
    const { client } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        ...BASE_PERMISSIONS, state: "permission_missing", accessibility: "missing", screenRecording: "unknown",
        nextStep: "Open Accessibility and turn on GOAT Computer Use. Then check again.",
      }),
    );
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    for (const text of ["Not allowed", "Not checked yet", "Open Accessibility and turn on GOAT Computer Use."]) {
      expect(container.textContent).toContain(text);
    }
    await clickAsync(container.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]'));
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility");
    expect(container.textContent).toContain("Drag GOAT Computer Use from the panel into the list");

    await clickAsync(container.querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Screen & System Audio Recording"]'));
    expect(openSystemSettings).toHaveBeenCalledWith("screen-recording");

    const disclosureBtn = container.querySelector<HTMLButtonElement>('button[data-cua-troubleshooting-toggle=""]');
    expect(disclosureBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(container.textContent).not.toContain("tccutil reset Accessibility");
    clickSync(disclosureBtn);
    expect(disclosureBtn?.getAttribute("aria-expanded")).toBe("true");
    for (const text of ["tccutil reset Accessibility si.goat.desktop.nightly.computer-use", "tccutil reset ScreenCapture si.goat.desktop.nightly.computer-use", "toggling the switch off and back on"]) {
      expect(container.textContent).toContain(text);
    }
  });

  it("passes resolved helperPath bundle target to Open guide and Open System Settings, and rejects untrusted/non-.app paths", async () => {
    const helperPath = "/Users/test/.goat2-dev/computer-use-helper/GOAT 2 Computer Use (Dev).app";
    expect(resolvePermissionGuideTarget({ ...BASE_PERMISSIONS, helperPath, grantee: { name: "GOAT 2 Computer Use (Dev)", bundleId: "si.goat.goat2.dev.computer-use" } })).toEqual({ bundlePath: helperPath, name: "GOAT 2 Computer Use (Dev)" });
    expect(resolvePermissionGuideTarget({ ...BASE_PERMISSIONS, showInFinderPath: "/Applications/GOAT 2 (Dev).app", grantee: { name: "GOAT 2 (Dev)", bundleId: "si.goat.goat2.dev" } })).toEqual({ bundlePath: "/Applications/GOAT 2 (Dev).app", name: "GOAT 2 (Dev)" });
    for (const bad of [{ ...BASE_PERMISSIONS, helperPath: "../evil.app" }, { ...BASE_PERMISSIONS, helperPath: "/Applications/../evil.app" }, { ...BASE_PERMISSIONS, helperPath: "/opt/goat/computer-use" }, null]) {
      expect(resolvePermissionGuideTarget(bad)).toBeUndefined();
    }

    const openSystemSettings = vi.fn().mockResolvedValue(true);
    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    setDesktop({ platform: "darwin", openSystemSettings, openPermissionGuide });

    const withHelper = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        ...BASE_PERMISSIONS, state: "permission_missing", accessibility: "missing", screenRecording: "missing",
        helperSource: "bundled", helperPath, grantee: { name: "GOAT 2 Computer Use (Dev)", bundleId: "si.goat.goat2.dev.computer-use" },
      }),
    );
    const view1 = await renderWithHost(withHelper.client, <ComputerUseSettingsMain />);
    await act(async () => {
      view1.container.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]')!.click();
      view1.container.querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Screen & System Audio Recording"]')!.click();
    });
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility", { bundlePath: helperPath, name: "GOAT 2 Computer Use (Dev)" });
    expect(openSystemSettings).toHaveBeenCalledWith("screen-recording", { bundlePath: helperPath, name: "GOAT 2 Computer Use (Dev)" });

    openPermissionGuide.mockClear();
    openSystemSettings.mockClear();
    const withUntrusted = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, state: "permission_missing", accessibility: "missing", helperPath: "../evil.app", showInFinderPath: "/opt/goat/computer-use" }),
    );
    const view2 = await renderWithHost(withUntrusted.client, <ComputerUseSettingsMain />);
    await act(async () => {
      view2.container.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]')!.click();
      view2.container.querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Accessibility"]')!.click();
    });
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility");
    expect(openPermissionGuide.mock.calls[0]).toHaveLength(1);
    expect(openSystemSettings).toHaveBeenCalledWith("accessibility");
    expect(openSystemSettings.mock.calls[0]).toHaveLength(1);
  });

  it("auto-closes the permission guide and clears the waiting hint when a watched grant arrives while unfocused", async () => {
    vi.useFakeTimers();
    try {
      let focused = true;
      vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
      vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
      const openPermissionGuide = vi.fn().mockResolvedValue(true);
      const closePermissionGuide = vi.fn().mockResolvedValue(true);
      setDesktop({ platform: "darwin", openSystemSettings: vi.fn().mockResolvedValue(true), openPermissionGuide, closePermissionGuide });

      const missingPerms: ComputerUsePermissions = {
        ...BASE_PERMISSIONS, state: "permission_missing", accessibility: "missing", screenRecording: "missing",
        helperSource: "installed", helperPath: "/Users/test/.goat2-dev/computer-use-helper/GOAT Computer Use.app",
      };
      const { client, fake } = makeFakeClient((f) => f.enableComputerUsePermissionsScene(missingPerms));

      const container = document.createElement("div");
      document.body.appendChild(container);
      const root = createRoot(container);
      cleanups.push(() => { act(() => root.unmount()); container.remove(); });
      const advance = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
      await act(async () => {
        root.render(<HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}><ComputerUseSettingsMain /></HostProvider>);
        await vi.advanceTimersByTimeAsync(20);
      });

      const guideBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]')!;
      const settingsBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Screen & System Audio Recording"]')!;

      await act(async () => { guideBtn.click(); await Promise.resolve(); });
      expect(container.textContent).toContain("Drag GOAT Computer Use from the panel into the list");
      expect(closePermissionGuide).not.toHaveBeenCalled();

      focused = false;
      fake.updateComputerUsePermissionsScene({ ...missingPerms, accessibility: "granted" });
      await advance(1550);
      expect(closePermissionGuide).toHaveBeenCalledTimes(1);
      expect(container.textContent).not.toContain("Drag GOAT Computer Use from the panel into the list");

      focused = true;
      await act(async () => { settingsBtn.click(); await Promise.resolve(); });
      focused = false;
      fake.updateComputerUsePermissionsScene({ ...missingPerms, state: "ready", accessibility: "granted", screenRecording: "granted" });
      await advance(1550);
      expect(closePermissionGuide).toHaveBeenCalledTimes(2);

      focused = true;
      await act(async () => { guideBtn.click(); await Promise.resolve(); });
      expect(closePermissionGuide).toHaveBeenCalledTimes(2);

      fake.updateComputerUsePermissionsScene({ ...missingPerms, accessibility: "missing", screenRecording: "granted" });
      await advance(1550);
      let resolveOpenGuide!: (opened: boolean) => void;
      openPermissionGuide.mockImplementationOnce(() => new Promise<boolean>((resolve) => { resolveOpenGuide = resolve; }));
      await clickAsync(guideBtn);
      fake.updateComputerUsePermissionsScene({ ...missingPerms, state: "ready", accessibility: "granted", screenRecording: "granted" });
      await advance(1550);
      expect(closePermissionGuide).toHaveBeenCalledTimes(2);
      await act(async () => { resolveOpenGuide(true); await Promise.resolve(); });
      expect(closePermissionGuide).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("toggles live computerUseEnabled ON -> OFF -> ON via updateSettings and reflects disabled state", async () => {
    setDesktop({ platform: "darwin" });
    const { client, fake } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: true, helperSource: "shared_goat1_nightly" }),
    );
    const updateSpy = vi.spyOn(client, "updateSettings");
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />, true, 40);

    const toggle = switchByLabel(container, "Enable Computer Use");
    expect(toggle?.disabled).toBe(false);
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Ready");

    await clickAsync(toggle);
    await flush(30);
    expect(updateSpy).toHaveBeenNthCalledWith(1, { computerUseEnabled: false });
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", computerUseEnabled: false }));
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector('[data-cua-toggle-card=""]')?.textContent).toContain("Disabled");
    expect(container.querySelector('[data-cua-toggle-card=""]')?.textContent).toContain("fail closed");
    expect(container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Disabled");

    await clickAsync(toggle);
    await flush(30);
    expect(updateSpy).toHaveBeenNthCalledWith(2, { computerUseEnabled: true });
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", computerUseEnabled: true }));
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Ready");
  });

  it("turns opt-in strict input guards on on the host from their own card", async () => {
    const { client, fake } = makeFakeClient((f) => f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: true }));
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />, true, 40);
    const guards = switchByLabel(container.querySelector('[data-cua-input-guards-card=""]')!, "Strict input guards");
    expect(guards?.getAttribute("aria-checked")).toBe("false");
    await clickAsync(guards);
    await flush(30);
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", cuaStrictInputGuards: true }));
    expect(guards?.getAttribute("aria-checked")).toBe("true");
  });

  it("rolls back optimistic toggle on updateSettings failure and reflects permissions.enabled=false when settings feed is refused", async () => {
    setDesktop({ platform: "darwin" });

    const failing = makeFakeClient((f) => f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: true }));
    vi.spyOn(failing.client, "updateSettings").mockResolvedValueOnce({
      type: "command_result", reqId: "r-fail", ok: false,
      error: { code: "permission_denied", reason: "not_allowed", message: "Settings write denied.", retryable: false },
    });
    const view1 = await renderWithHost(failing.client, <ComputerUseSettingsMain />, true, 40);
    const toggle1 = switchByLabel(view1.container, "Enable Computer Use");
    expect(toggle1?.getAttribute("aria-checked")).toBe("true");
    await clickAsync(toggle1);
    await flush(20);
    expect(toggle1?.getAttribute("aria-checked")).toBe("true");
    expect(view1.container.querySelector('[data-cua-toggle-card=""] [role="alert"]')?.textContent).toContain("Settings write denied.");

    const refusedHost = makeFakeClient((f) => {
      f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: false });
      const origSend = f.send.bind(f);
      f.send = (frame) => {
        if (frame.type === "subscribe_settings") {
          (f as unknown as { emit: (ev: unknown) => void }).emit({ type: "error", subId: frame.subId, code: "not_available", message: "Settings unavailable" });
          return;
        }
        origSend(frame);
      };
    });
    const view2 = await renderWithHost(refusedHost.client, <ComputerUseSettingsMain />, true, 40);
    const toggle2 = switchByLabel(view2.container, "Enable Computer Use");
    expect(toggle2?.disabled).toBe(true);
    expect(toggle2?.getAttribute("aria-checked")).toBe("false");
    expect(view2.container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Disabled");
  });

  it("renders Windows and Linux readiness checklists, OS file manager reveal, and zero macOS copy leaks", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    const writeText = setClipboard();

    setDesktop({ platform: "linux", revealInFinder });
    const linuxPath = "/home/jun/.local/share/goat2/cua-driver";
    const linuxHost = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        platform: "linux", state: "permission_missing", accessibility: "missing", screenRecording: "granted",
        nextStep: "Enable AT-SPI accessibility and approve the Wayland desktop portal.",
        helperSource: "installed", helperPath: linuxPath, showInFinderPath: linuxPath, checkedAt: 1730000000000,
      } as unknown as ComputerUsePermissions),
    );
    const linuxView = await renderWithHost(linuxHost.client, <ComputerUseSettingsMain />);
    for (const text of ["Linux desktop session", "AT-SPI", "Wayland", "gsettings set org.gnome.desktop.interface toolkit-accessibility true", "Enable AT-SPI accessibility and approve the Wayland desktop portal."]) {
      expect(linuxView.container.textContent).toContain(text);
    }
    expect(linuxView.container.textContent).not.toMatch(/macOS|Show in Finder|Bundle ID|Accessibility and Screen Recording/i);
    expect(linuxView.container.querySelector('button[aria-label^="Open guide"]')).toBeNull();
    expect(linuxView.container.querySelector('button[aria-label^="Open System Settings"]')).toBeNull();

    const filesBtn = linuxView.container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(filesBtn?.textContent).toBe("Show in Files");
    expect(filesBtn?.disabled).toBe(false);
    await clickAsync(filesBtn);
    expect(revealInFinder).toHaveBeenCalledWith(linuxPath);

    await clickAsync(linuxView.container.querySelector<HTMLButtonElement>('button[data-cua-copy-command="atspi"]'));
    expect(writeText).toHaveBeenCalledWith("gsettings set org.gnome.desktop.interface toolkit-accessibility true");

    revealInFinder.mockClear();
    setDesktop({ platform: "win32", revealInFinder });
    const winPath = "C:\\Users\\jun\\.goat2\\bin\\cua-driver.exe";
    const winHost = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        platform: "windows", state: "helper_unreachable", accessibility: "unknown", screenRecording: "unknown",
        nextStep: null, helperSource: "installed", helperPath: winPath, showInFinderPath: winPath, checkedAt: 1730000000000,
      } as unknown as ComputerUsePermissions),
    );
    const winView = await renderWithHost(winHost.client, <ComputerUseSettingsMain />);
    for (const text of ["Windows desktop session", "UI Automation", "Session 0"]) expect(winView.container.textContent).toContain(text);
    expect(winView.container.querySelector('[data-cua-helper-path=""]')?.textContent).toBe(winPath);
    expect(winView.container.querySelector('[data-cua-helper-unreachable-banner=""]')).not.toBeNull();
    expect(winView.container.textContent).not.toMatch(/macOS|Show in Finder|Bundle ID|Accessibility and Screen Recording/i);
    expect(winView.container.querySelector('button[aria-label^="Open guide"]')).toBeNull();

    const explorerBtn = winView.container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(explorerBtn?.textContent).toBe("Show in Explorer");
    expect(explorerBtn?.disabled).toBe(false);
    await clickAsync(explorerBtn);
    expect(revealInFinder).toHaveBeenCalledWith(winPath);

    clickSync(winView.container.querySelector<HTMLButtonElement>('button[data-cua-troubleshooting-toggle=""]'));
    for (const text of ["UAC", "UIPI", "Session 0"]) expect(winView.container.textContent).toContain(text);
  });

  it("integrates C5-47 Allowed Apps & Revoke end-to-end with FakeHost and gates cleanly when capability is false", async () => {
    setDesktop({ platform: "darwin" });
    const disabled = makeFakeClient();
    const viewDisabled = await renderWithHost(disabled.client, <ComputerUseSettingsMain />);
    expect(disabled.fake.received.some((f) => f.type === "list_computer_use_apps")).toBe(false);
    expect(viewDisabled.container.textContent).toContain("not advertised by this host yet");

    const enabled = makeFakeClient((f) => {
      f.enableComputerUsePermissionsScene(BASE_PERMISSIONS);
      f.enableComputerUseAppsScene({ [Object.keys(f.world.threads)[0]!]: ["Notes", "Safari"] });
    });
    const viewEnabled = await renderWithHost(enabled.client, <ComputerUseSettingsMain />, true, 50);
    expect(viewEnabled.container.textContent).toContain("Notes");
    expect(viewEnabled.container.textContent).toContain("Safari");

    await clickAsync(viewEnabled.container.querySelector<HTMLButtonElement>('button[aria-label^="Revoke Notes"]'));
    await flush(30);
    expect(viewEnabled.container.textContent).not.toContain("Notes");
    expect(viewEnabled.container.textContent).toContain("Safari");
    expect(enabled.fake.received.find((f) => f.type === "revoke_computer_use_app")).toMatchObject({
      type: "revoke_computer_use_app", threadId: enabled.firstThreadId, app: "Notes",
    });
  });

  it("skips remote machine cards when scanning local C5-47 allowed apps so remote threads never trigger thread_not_found alerts", async () => {
    setDesktop({ platform: "darwin" });
    const remoteThreadId = "remote-thread-1";
    const { client, fake } = makeFakeClient((f) => {
      f.enableComputerUsePermissionsScene(BASE_PERMISSIONS);
      f.enableComputerUseAppsScene({});
      const sampleCard = f.world.threads[Object.keys(f.world.threads)[0]!]!.card;
      const originalSend = f.send.bind(f);
      f.send = (frame) => {
        originalSend(frame);
        if (frame.type === "subscribe_cards") {
          (f as unknown as { emit: (ev: unknown) => void }).emit({
            type: "card_changed",
            subId: frame.subId,
            card: { ...sampleCard, id: remoteThreadId, title: "Remote Mac Studio thread", updatedAt: "2099-01-01T00:00:00.000Z", machine: { nodeId: "remote-mac-studio", name: "Mac Studio" } },
          });
        }
      };
    });

    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />, true, 60);
    expect(client.getSnapshot().state.cards[threadKey(remoteThreadId, { nodeId: "remote-mac-studio" })]?.machine?.nodeId).toBe("remote-mac-studio");
    expect(client.getSnapshot().state.cards[remoteThreadId]).toBeUndefined();
    const listFrames = fake.received.filter((f): f is Extract<typeof f, { type: "list_computer_use_apps" }> => f.type === "list_computer_use_apps");
    expect(listFrames.some((f) => f.threadId === remoteThreadId)).toBe(false);
    expect(container.querySelector('[data-cua-allowed-apps=""] [role="alert"]')).toBeNull();
    expect(container.textContent).toContain("No apps always allowed in recent conversations.");
  });

  it("disables Revoke while a reload is in flight and never lets a stale reload resurrect a revoked app", async () => {
    setDesktop({ platform: "darwin" });
    const { client, fake, firstThreadId } = makeFakeClient((f) => {
      f.enableComputerUsePermissionsScene(BASE_PERMISSIONS);
      f.enableComputerUseAppsScene({ [Object.keys(f.world.threads)[0]!]: ["Notes", "Safari"] });
    });
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />, true, 50);
    expect(container.textContent).toContain("Notes");
    expect(container.textContent).toContain("Safari");

    const pendingReloads: Array<() => void> = [];
    const realCommand = client.command.bind(client);
    vi.spyOn(client, "command").mockImplementation((body, reqId) => {
      if (body.type === "list_computer_use_apps" && body.threadId === firstThreadId) {
        return new Promise((resolve) => {
          pendingReloads.push(() =>
            resolve({ type: "command_result", ok: true, reqId: "stale-reload", value: { computerUseApps: { threadId: firstThreadId, apps: [{ app: "Notes" }, { app: "Safari" }] } } }),
          );
        });
      }
      return realCommand(body, reqId);
    });

    await clickAsync([...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Refresh") ?? null);
    expect(container.querySelector<HTMLButtonElement>('button[aria-label^="Revoke Notes"]')?.disabled).toBe(true);

    await act(async () => { for (const resolve of pendingReloads.splice(0)) resolve(); });
    await flush(30);
    expect(fake.received.some((f) => f.type === "revoke_computer_use_app")).toBe(false);
  });
});
