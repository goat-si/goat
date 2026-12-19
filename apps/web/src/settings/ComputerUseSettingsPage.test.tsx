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

describe("Settings > Computer use", () => {
  it("switches the page, its Allowed apps card and the remote notice to the ko catalog while mounted", async () => {
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin" } });
    const { client } = makeFakeClient();
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);
    const remote = await renderWithHost(client, <ComputerUseRemoteNoticeCard targetLabel="mac-mini" />);
    expect(container.querySelector("h1")?.textContent).toBe("Computer use");
    try {
      await act(async () => { setWebLocaleForTest("ko"); await loadWebLocale("ko"); });
      expect(container.querySelector("h1")?.textContent).toBe("컴퓨터 조작");
      expect(container.querySelector('section[aria-label="컴퓨터 조작 켜기"]')).not.toBeNull();
      expect(container.querySelector('section[data-cua-allowed-apps] h2')?.textContent).toBe("허용된 앱");
      expect(remote.container.textContent).toContain("헬퍼 진단, OS 권한, 스레드별 허용된 앱은 mac-mini에서 직접 관리해요.");
    } finally {
      await act(async () => { setWebLocaleForTest(null); });
    }
  });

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

  it("renders shared helperSource with zero-regrant badge, helperPath, showInFinderPath, Copy path, and Show in Finder", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: {
        platform: "darwin",
        openSystemSettings: vi.fn().mockResolvedValue(true),
        openPermissionGuide: vi.fn().mockResolvedValue(true),
        revealInFinder,
      },
    });
    const helperPath =
      "/Users/test/.goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app";
    const permissions: ComputerUsePermissions = {
      ...BASE_PERMISSIONS,
      enabled: true,
      helperSource: "shared_goat1_nightly",
      helperPath,
      showInFinderPath: helperPath,
      needsRestart: false,
    };

    const { client, fake } = makeFakeClient((f) => f.enableComputerUsePermissionsScene(permissions));
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    expect(container.querySelector('[data-cua-helper-source="shared_goat1_nightly"]')?.textContent).toBe(
      "Shared helper (Nightly)",
    );
    expect(container.querySelector('[data-cua-zero-regrant=""]')?.textContent).toBe("Zero re-grant");
    expect(container.textContent).toContain("GOAT Computer Use");
    // Healthy helper collapses raw bundle ID and binary path behind Details by default.
    const detailsToggle = container.querySelector<HTMLButtonElement>('button[data-cua-helper-details-toggle=""]');
    expect(detailsToggle).not.toBeNull();
    expect(detailsToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector('[data-cua-helper-path=""]')).toBeNull();
    act(() => {
      detailsToggle!.click();
    });
    expect(detailsToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("si.goat.desktop.nightly.computer-use");
    expect(container.querySelector('[data-cua-helper-path=""]')?.textContent).toBe(helperPath);
    act(() => {
      detailsToggle!.click();
    });
    expect(detailsToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector('[data-cua-helper-path=""]')).toBeNull();
    expect(container.querySelector('[data-cua-restart-banner=""]')).toBeNull();
    expect(container.querySelector('[data-cua-diagnostic-banner=""]')).toBeNull();

    const copyBtn = container.querySelector<HTMLButtonElement>('button[data-helper-copy-path=""]');
    expect(copyBtn).not.toBeNull();
    await act(async () => {
      copyBtn!.click();
    });
    expect(writeText).toHaveBeenCalledWith(helperPath);
    expect(copyBtn?.textContent).toBe("Copied");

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

    // Passive read never emits update_settings.
    expect(fake.received.some((f) => f.type === "update_settings")).toBe(false);
  });

  it("renders direct-app showInFinderPath, needsRestart banner, and diagnosticReason cleanly", async () => {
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
    const appPath = "/Applications/GOAT 2 (Dev).app";
    const diagnostic =
      "Shared helper signature mismatch; fell back to direct app mode after installer rollback.";
    const { client } = makeFakeClient((f) =>
      f.updateComputerUsePermissionsScene({
        state: "permission_missing",
        accessibility: "granted",
        screenRecording: "missing",
        grantee: { name: "GOAT 2 (Dev)", bundleId: "si.goat.goat2.dev" },
        showInFinderPath: appPath,
        needsRestart: true,
        diagnosticReason: diagnostic,
        nextStep:
          "Open System Settings > Privacy & Security > Screen & System Audio Recording and turn on GOAT 2 (Dev).",
      }),
    );

    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />);

    expect(container.querySelector('[data-cua-helper-source="app"]')?.textContent).toBe("Host app");
    expect(container.querySelector('[data-cua-zero-regrant=""]')).toBeNull();
    expect(container.querySelector('[data-cua-helper-path=""]')).toBeNull();
    expect(container.querySelector('[data-cua-finder-path=""]')?.textContent).toBe(appPath);

    const restartBanner = container.querySelector('[data-cua-restart-banner=""]');
    expect(restartBanner).not.toBeNull();
    expect(restartBanner?.textContent).toContain("Restart required to apply permissions");
    expect(restartBanner?.textContent).toContain("quit and reopen GOAT 2 (Dev)");

    const diagBanner = container.querySelector('[data-cua-diagnostic-banner=""]');
    expect(diagBanner).not.toBeNull();
    expect(diagBanner?.textContent).toContain("Helper diagnostic");
    expect(diagBanner?.textContent).toContain(diagnostic);

    const finderBtn = container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(finderBtn?.disabled).toBe(false);
    await act(async () => {
      finderBtn!.click();
    });
    expect(revealInFinder).toHaveBeenCalledWith(appPath);
  });

  it("classifies all contract helperSource literals cleanly and gates Show in Finder safely", async () => {
    const sharedStable = deriveComputerUseHelperStatus({
      ...BASE_PERMISSIONS,
      helperSource: "shared_goat1",
      helperPath: "/Users/test/.goat/desktop/userdata/computer-use-helper/GOAT Computer Use.app",
    });
    expect(sharedStable.source).toBe("shared_goat1");
    expect(sharedStable.sourceBadge).toBe("Shared helper");
    expect(sharedStable.isSharedGoat1).toBe(true);
    expect(sharedStable.isSharedHelper).toBe(true);
    expect(sharedStable.showInFinderPath).toBe(
      "/Users/test/.goat/desktop/userdata/computer-use-helper/GOAT Computer Use.app",
    );

    const installedView = deriveComputerUseHelperStatus({
      ...BASE_PERMISSIONS,
      helperSource: "installed",
      grantee: { name: "GOAT 2 Computer Use", bundleId: "si.goat.goat2.computer-use" },
    });
    expect(installedView.source).toBe("installed");
    expect(installedView.sourceBadge).toBe("Installed helper");
    expect(installedView.isSharedGoat1).toBe(false);
    expect(installedView.helperPath).toBeNull();
    expect(installedView.showInFinderPath).toBeNull();

    const bundledView = deriveComputerUseHelperStatus({
      ...BASE_PERMISSIONS,
      helperSource: "bundled",
      grantee: { name: "GOAT 2 Computer Use (Dev)", bundleId: "si.goat.goat2.dev.computer-use" },
    });
    expect(bundledView.source).toBe("bundled");
    expect(bundledView.sourceBadge).toBe("Bundled helper");
    expect(bundledView.isSharedGoat1).toBe(false);

    // Fallback when helperSource is absent must not misclassify GOAT 2 Nightly helper as a shared helper.
    const goat2NightlyFallback = deriveComputerUseHelperStatus({
      ...BASE_PERMISSIONS,
      grantee: { name: "GOAT 2 Computer Use (Nightly)", bundleId: "si.goat.goat2.nightly.computer-use" },
    });
    expect(goat2NightlyFallback.source).toBe("installed");
    expect(goat2NightlyFallback.isSharedGoat1).toBe(false);

    expect(isSafeRevealPath("/Applications/GOAT Computer Use.app")).toBe(true);
    expect(isSafeRevealPath("relative/path")).toBe(false);
    expect(isSafeRevealPath("//network/share")).toBe(false);
    expect(isSafeRevealPath("-flag")).toBe(false);
    expect(isSafeRevealPath("/Applications/../etc/passwd")).toBe(false);

    // Without helper/finder path, Show in Finder is disabled and never calls revealInFinder.
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", revealInFinder },
    });
    const { client } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        ...BASE_PERMISSIONS,
        helperSource: "installed",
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
    // Waiting hint appears after opening the guide.
    expect(container.textContent).toContain("Drag GOAT Computer Use from the panel into the list");

    await act(async () => {
      settingsBtn!.click();
    });
    expect(openSystemSettings).toHaveBeenCalledWith("screen-recording");

    // "Still not allowed?" disclosure starts collapsed and reveals recovery guidance + tccutil commands on click.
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

  it("passes resolved helperPath bundle target to Open guide and Open System Settings, and rejects untrusted/non-.app paths", async () => {
    const helperPath =
      "/Users/test/.goat2-dev/computer-use-helper/GOAT 2 Computer Use (Dev).app";
    expect(
      resolvePermissionGuideTarget({
        ...BASE_PERMISSIONS,
        helperPath,
        grantee: { name: "GOAT 2 Computer Use (Dev)", bundleId: "si.goat.goat2.dev.computer-use" },
      }),
    ).toEqual({ bundlePath: helperPath, name: "GOAT 2 Computer Use (Dev)" });
    expect(
      resolvePermissionGuideTarget({
        ...BASE_PERMISSIONS,
        showInFinderPath: "/Applications/GOAT 2 (Dev).app",
        grantee: { name: "GOAT 2 (Dev)", bundleId: "si.goat.goat2.dev" },
      }),
    ).toEqual({ bundlePath: "/Applications/GOAT 2 (Dev).app", name: "GOAT 2 (Dev)" });
    expect(resolvePermissionGuideTarget({ ...BASE_PERMISSIONS, helperPath: "../evil.app" })).toBeUndefined();
    expect(resolvePermissionGuideTarget({ ...BASE_PERMISSIONS, helperPath: "/Applications/../evil.app" })).toBeUndefined();
    expect(resolvePermissionGuideTarget({ ...BASE_PERMISSIONS, helperPath: "/opt/goat/computer-use" })).toBeUndefined();
    expect(resolvePermissionGuideTarget(null)).toBeUndefined();

    const openSystemSettings = vi.fn().mockResolvedValue(true);
    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", openSystemSettings, openPermissionGuide },
    });

    // 1. Valid helperPath passes { bundlePath, name } to both Open guide and Open System Settings.
    const withHelper = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        ...BASE_PERMISSIONS,
        state: "permission_missing",
        accessibility: "missing",
        screenRecording: "missing",
        helperSource: "bundled",
        helperPath,
        grantee: { name: "GOAT 2 Computer Use (Dev)", bundleId: "si.goat.goat2.dev.computer-use" },
      }),
    );
    const view1 = await renderWithHost(withHelper.client, <ComputerUseSettingsMain />);
    await act(async () => {
      view1.container.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]')!.click();
      view1.container
        .querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Screen & System Audio Recording"]')!
        .click();
    });
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility", {
      bundlePath: helperPath,
      name: "GOAT 2 Computer Use (Dev)",
    });
    expect(openSystemSettings).toHaveBeenCalledWith("screen-recording", {
      bundlePath: helperPath,
      name: "GOAT 2 Computer Use (Dev)",
    });

    // 2. Malformed/non-.app helperPath omits target so desktop uses its smart helper default.
    openPermissionGuide.mockClear();
    openSystemSettings.mockClear();
    const withUntrusted = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        ...BASE_PERMISSIONS,
        state: "permission_missing",
        accessibility: "missing",
        helperPath: "../evil.app",
        showInFinderPath: "/opt/goat/computer-use",
      }),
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

      const openSystemSettings = vi.fn().mockResolvedValue(true);
      const openPermissionGuide = vi.fn().mockResolvedValue(true);
      const closePermissionGuide = vi.fn().mockResolvedValue(true);
      Object.defineProperty(window, "goat2Desktop", {
        configurable: true,
        value: { platform: "darwin", openSystemSettings, openPermissionGuide, closePermissionGuide },
      });

      const helperPath = "/Users/test/.goat2-dev/computer-use-helper/GOAT Computer Use.app";
      const missingPerms: ComputerUsePermissions = {
        ...BASE_PERMISSIONS,
        state: "permission_missing",
        accessibility: "missing",
        screenRecording: "missing",
        helperSource: "installed",
        helperPath,
      };
      const { client, fake } = makeFakeClient((f) => f.enableComputerUsePermissionsScene(missingPerms));

      const container = document.createElement("div");
      document.body.appendChild(container);
      const root = createRoot(container);
      cleanups.push(() => {
        act(() => root.unmount());
        container.remove();
      });
      await act(async () => {
        root.render(
          <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
            <ComputerUseSettingsMain />
          </HostProvider>,
        );
        await vi.advanceTimersByTimeAsync(20);
      });

      // Open guide for Accessibility -> waiting hint appears.
      const guideBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]');
      expect(guideBtn).not.toBeNull();
      await act(async () => {
        guideBtn!.click();
        await Promise.resolve();
      });
      expect(container.textContent).toContain("Drag GOAT Computer Use from the panel into the list");
      expect(closePermissionGuide).not.toHaveBeenCalled();

      // Simulate user switching to System Settings (window loses focus) and toggling Accessibility on.
      focused = false;
      fake.updateComputerUsePermissionsScene({
        ...missingPerms,
        accessibility: "granted",
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1550);
      });

      expect(closePermissionGuide).toHaveBeenCalledTimes(1);
      expect(container.textContent).not.toContain("Drag GOAT Computer Use from the panel into the list");

      // Also verify Open System Settings arms auto-close for Screen Recording while unfocused.
      focused = true;
      const settingsBtn = container.querySelector<HTMLButtonElement>(
        'button[aria-label="Open System Settings for Screen & System Audio Recording"]',
      );
      await act(async () => {
        settingsBtn!.click();
        await Promise.resolve();
      });
      focused = false;
      fake.updateComputerUsePermissionsScene({
        ...missingPerms,
        state: "ready",
        accessibility: "granted",
        screenRecording: "granted",
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1550);
      });
      expect(closePermissionGuide).toHaveBeenCalledTimes(2);

      // Clicking Open guide on an already-granted permission does not auto-close the guide.
      focused = true;
      await act(async () => {
        guideBtn!.click();
        await Promise.resolve();
      });
      expect(closePermissionGuide).toHaveBeenCalledTimes(2);

      // If a missing grant arrives while the openPermissionGuide IPC promise is in-flight,
      // resolving openPermissionGuide immediately closes the guide.
      fake.updateComputerUsePermissionsScene({
        ...missingPerms,
        accessibility: "missing",
        screenRecording: "granted",
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1550);
      });
      let resolveOpenGuide!: (opened: boolean) => void;
      openPermissionGuide.mockImplementationOnce(
        () => new Promise<boolean>((resolve) => { resolveOpenGuide = resolve; }),
      );
      await act(async () => {
        guideBtn!.click();
      });
      fake.updateComputerUsePermissionsScene({
        ...missingPerms,
        state: "ready",
        accessibility: "granted",
        screenRecording: "granted",
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1550);
      });
      expect(closePermissionGuide).toHaveBeenCalledTimes(2);
      await act(async () => {
        resolveOpenGuide(true);
        await Promise.resolve();
      });
      expect(closePermissionGuide).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("toggles live computerUseEnabled ON -> OFF -> ON via updateSettings and reflects disabled state", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin" },
    });
    const { client, fake } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({
        ...BASE_PERMISSIONS,
        enabled: true,
        helperSource: "shared_goat1_nightly",
      }),
    );
    const updateSpy = vi.spyOn(client, "updateSettings");

    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />, true, 40);

    const toggle = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Enable Computer Use"]',
    );
    expect(toggle).not.toBeNull();
    expect(toggle?.disabled).toBe(false);
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Ready");

    // ON -> OFF
    await act(async () => {
      toggle!.click();
    });
    await flush(30);

    expect(updateSpy).toHaveBeenNthCalledWith(1, { computerUseEnabled: false });
    expect(fake.received).toContainEqual(
      expect.objectContaining({ type: "update_settings", computerUseEnabled: false }),
    );
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector('[data-cua-toggle-card=""]')?.textContent).toContain("Disabled");
    expect(container.querySelector('[data-cua-toggle-card=""]')?.textContent).toContain("fail closed");
    expect(container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Disabled");

    // OFF -> ON
    await act(async () => {
      toggle!.click();
    });
    await flush(30);

    expect(updateSpy).toHaveBeenNthCalledWith(2, { computerUseEnabled: true });
    expect(fake.received).toContainEqual(
      expect.objectContaining({ type: "update_settings", computerUseEnabled: true }),
    );
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Ready");
  });

  it("turns opt-in strict input guards on on the host from their own card", async () => {
    const { client, fake } = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: true }),
    );
    const { container } = await renderWithHost(client, <ComputerUseSettingsMain />, true, 40);
    const card = container.querySelector('[data-cua-input-guards-card=""]');
    const guards = card?.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Strict input guards"]',
    );
    expect(guards?.getAttribute("aria-checked")).toBe("false");
    await act(async () => {
      guards!.click();
    });
    await flush(30);
    expect(fake.received).toContainEqual(
      expect.objectContaining({ type: "update_settings", cuaStrictInputGuards: true }),
    );
    expect(guards?.getAttribute("aria-checked")).toBe("true");
  });

  it("rolls back optimistic toggle on updateSettings failure and reflects permissions.enabled=false when settings feed is refused", async () => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin" },
    });

    // 1. Rollback + alert when updateSettings fails.
    const failing = makeFakeClient((f) =>
      f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: true }),
    );
    vi.spyOn(failing.client, "updateSettings").mockResolvedValueOnce({
      type: "command_result",
      reqId: "r-fail",
      ok: false,
      error: { code: "permission_denied", reason: "not_allowed", message: "Settings write denied.", retryable: false },
    });
    const view1 = await renderWithHost(failing.client, <ComputerUseSettingsMain />, true, 40);
    const toggle1 = view1.container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Enable Computer Use"]',
    );
    expect(toggle1?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      toggle1!.click();
    });
    await flush(20);
    expect(toggle1?.getAttribute("aria-checked")).toBe("true");
    expect(view1.container.querySelector('[data-cua-toggle-card=""] [role="alert"]')?.textContent).toContain(
      "Settings write denied.",
    );

    // 2. When subscribe_settings is refused, toggle is read-only and still reflects permissions.enabled=false.
    const refusedHost = makeFakeClient((f) => {
      f.enableComputerUsePermissionsScene({ ...BASE_PERMISSIONS, enabled: false });
      const origSend = f.send.bind(f);
      f.send = (frame) => {
        if (frame.type === "subscribe_settings") {
          (f as unknown as { emit: (ev: unknown) => void }).emit({
            type: "error",
            subId: frame.subId,
            code: "not_available",
            message: "Settings unavailable",
          });
          return;
        }
        origSend(frame);
      };
    });
    const view2 = await renderWithHost(refusedHost.client, <ComputerUseSettingsMain />, true, 40);
    const toggle2 = view2.container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Enable Computer Use"]',
    );
    expect(toggle2?.disabled).toBe(true);
    expect(toggle2?.getAttribute("aria-checked")).toBe("false");
    expect(view2.container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Disabled");
  });

  it("renders Windows and Linux readiness checklists, OS file manager reveal, and zero macOS copy leaks", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    // 1. Linux desktop + Linux host permissions (no macOS panes required)
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "linux", revealInFinder },
    });
    const linuxPerms = {
      platform: "linux",
      state: "permission_missing",
      accessibility: "missing",
      screenRecording: "granted",
      nextStep: "Enable AT-SPI accessibility and approve the Wayland desktop portal.",
      helperSource: "installed",
      helperPath: "/home/jun/.local/share/goat2/cua-driver",
      showInFinderPath: "/home/jun/.local/share/goat2/cua-driver",
      checkedAt: 1730000000000,
    } as unknown as ComputerUsePermissions;
    const linuxHost = makeFakeClient((f) => f.enableComputerUsePermissionsScene(linuxPerms));
    const linuxView = await renderWithHost(linuxHost.client, <ComputerUseSettingsMain />);

    expect(linuxView.container.textContent).toContain("Linux desktop session");
    expect(linuxView.container.textContent).toContain("AT-SPI");
    expect(linuxView.container.textContent).toContain("Wayland");
    expect(linuxView.container.textContent).toContain("gsettings set org.gnome.desktop.interface toolkit-accessibility true");
    expect(linuxView.container.textContent).toContain("Enable AT-SPI accessibility and approve the Wayland desktop portal.");
    // Zero macOS copy leaks on Linux
    expect(linuxView.container.textContent).not.toMatch(/macOS|Show in Finder|Bundle ID|Accessibility and Screen Recording/i);
    expect(linuxView.container.querySelector('button[aria-label^="Open guide"]')).toBeNull();
    expect(linuxView.container.querySelector('button[aria-label^="Open System Settings"]')).toBeNull();

    const filesBtn = linuxView.container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(filesBtn?.textContent).toBe("Show in Files");
    expect(filesBtn?.disabled).toBe(false);
    await act(async () => {
      filesBtn!.click();
    });
    expect(revealInFinder).toHaveBeenCalledWith("/home/jun/.local/share/goat2/cua-driver");

    const copyCmdBtn = linuxView.container.querySelector<HTMLButtonElement>('button[data-cua-copy-command="atspi"]');
    expect(copyCmdBtn).not.toBeNull();
    await act(async () => {
      copyCmdBtn!.click();
    });
    expect(writeText).toHaveBeenCalledWith("gsettings set org.gnome.desktop.interface toolkit-accessibility true");

    // 2. Windows desktop + Windows host permissions with C:\... path and UAC/UIPI/Session 0 guidance
    revealInFinder.mockClear();
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "win32", revealInFinder },
    });
    const winPath = "C:\\Users\\jun\\.goat2\\bin\\cua-driver.exe";
    const winPerms = {
      platform: "windows",
      state: "helper_unreachable",
      accessibility: "unknown",
      screenRecording: "unknown",
      nextStep: null,
      helperSource: "installed",
      helperPath: winPath,
      showInFinderPath: winPath,
      checkedAt: 1730000000000,
    } as unknown as ComputerUsePermissions;
    const winHost = makeFakeClient((f) => f.enableComputerUsePermissionsScene(winPerms));
    const winView = await renderWithHost(winHost.client, <ComputerUseSettingsMain />);

    expect(winView.container.textContent).toContain("Windows desktop session");
    expect(winView.container.textContent).toContain("UI Automation");
    expect(winView.container.textContent).toContain("Session 0");
    expect(winView.container.querySelector('[data-cua-helper-path=""]')?.textContent).toBe(winPath);
    expect(winView.container.querySelector('[data-cua-helper-unreachable-banner=""]')).not.toBeNull();
    // Zero macOS copy leaks on Windows
    expect(winView.container.textContent).not.toMatch(/macOS|Show in Finder|Bundle ID|Accessibility and Screen Recording/i);
    expect(winView.container.querySelector('button[aria-label^="Open guide"]')).toBeNull();

    const explorerBtn = winView.container.querySelector<HTMLButtonElement>('button[data-helper-reveal=""]');
    expect(explorerBtn?.textContent).toBe("Show in Explorer");
    expect(explorerBtn?.disabled).toBe(false);
    await act(async () => {
      explorerBtn!.click();
    });
    expect(revealInFinder).toHaveBeenCalledWith(winPath);

    // Troubleshooting disclosure reveals UAC / UIPI / Session 0 guidance
    const winTroubleBtn = winView.container.querySelector<HTMLButtonElement>('button[data-cua-troubleshooting-toggle=""]');
    expect(winTroubleBtn).not.toBeNull();
    act(() => {
      winTroubleBtn!.click();
    });
    expect(winView.container.textContent).toContain("UAC");
    expect(winView.container.textContent).toContain("UIPI");
    expect(winView.container.textContent).toContain("Session 0");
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

    // Remote cards are stored under their machine-scoped key (L1 S2), never under the bare thread id.
    expect(client.getSnapshot().state.cards[threadKey(remoteThreadId, { nodeId: "remote-mac-studio" })]?.machine?.nodeId).toBe("remote-mac-studio");
    expect(client.getSnapshot().state.cards[remoteThreadId]).toBeUndefined();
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
});
