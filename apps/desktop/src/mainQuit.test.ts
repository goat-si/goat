import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { DesktopPowerGuard } from "./app/DesktopPowerGuard.ts";
import { putWindowsAway } from "./finishWindows.ts";
import { hasLeft, leavePopups } from "./preview/leavePopups.ts";
import type { HostSupervisor } from "./hostSupervisor.ts";
import { classifyMacTccQuitEvent, type MacQuitSenderIdentity } from "./macTccQuitFilter.ts";
import { createMainQuit, findMatchingCrashpadPids, findStaleCrashpadPids, sweepStaleMacCrashpadHandlers, type MainQuitContext } from "./mainQuit.ts";

interface FakeQuitEvent {
  defaultPrevented: boolean;
  preventDefault(): void;
  reason?: string;
  spid?: number;
  appleEvent?: Record<string, unknown>;
}

function makeQuitEvent(extra: Partial<Omit<FakeQuitEvent, "defaultPrevented" | "preventDefault">> = {}): FakeQuitEvent {
  const evt: FakeQuitEvent = {
    defaultPrevented: false,
    preventDefault() {
      evt.defaultPrevented = true;
    },
    ...extra,
  };
  return evt;
}

function createHarness(overrides: {
  readonly platform?: NodeJS.Platform;
  readonly ownPid?: number;
  readonly busyThreads?: number;
  readonly dialogHandler?: () => Promise<{ readonly response: number }>;
  readonly resolveProcessIdentity?: (pid: number) => MacQuitSenderIdentity | null;
  readonly isMacTccPermissionGuideOpen?: () => boolean;
  readonly hasFocusedWindow?: () => boolean;
  /** The app is attached to a host it did not start in this run. */
  readonly attached?: { readonly stop: "stopped" | "busy" | "refused" | "none" };
  readonly installOnQuitVersion?: string;
  readonly executeJavaScript?: () => Promise<unknown>;
  readonly detaches?: () => Promise<boolean>;
  readonly leavesPopups?: () => Promise<boolean>;
} = {}) {
  let isShown = true;
  const window = {
    isDestroyed: () => false, isVisible: () => isShown, isFullScreen: () => false, once() {},
    hide() { isShown = false; }, show() { isShown = true; }, focus() {},
    webContents: { isDestroyed: () => false, once() {}, setBackgroundThrottling() {}, executeJavaScript: overrides.executeJavaScript },
  } as unknown as Electron.BrowserWindow;
  const listeners = new Map<string, Array<(event: Electron.Event) => void>>();
  const logs: string[] = [];
  let dialogCalls = 0;
  let hostStopCalls = 0;
  const hostUpdateStops: unknown[] = [];
  let shellStopCalls = 0;
  let installOnQuitCalls = 0;
  let cancelHandOffCalls = 0;
  let quitCalls = 0;
  const exitCodes: number[] = [];

  const app = {
    on(event: string, listener: (event: Electron.Event) => void) {
      const list = listeners.get(event) ?? [];
      list.push(listener);
      listeners.set(event, list);
      return app;
    },
    quit() {
      quitCalls += 1;
      const evt = makeQuitEvent();
      for (const listener of listeners.get("before-quit") ?? []) {
        listener(evt as unknown as Electron.Event);
      }
      if (!evt.defaultPrevented) {
        const willEvt = makeQuitEvent();
        mainQuit.finishWillQuit(willEvt as unknown as Electron.Event);
      }
    },
    exit(code = 0) {
      exitCodes.push(code);
    },
  };

  const dialog = {
    showMessageBox: async () => {
      dialogCalls += 1;
      if (overrides.dialogHandler) return overrides.dialogHandler();
      return { response: 2, checkboxChecked: false };
    },
  } as unknown as MainQuitContext["dialog"];

  const supervisor = {
    state: { phase: "ready", mode: overrides.attached ? "attached" : "owned", pid: 4242 } as { phase: string; mode: string | null; pid: number | null },
    stopForUpdate: async (version: string, force: boolean) => {
      hostUpdateStops.push([version, force]);
      const kind = overrides.attached?.stop ?? "none";
      if (kind === "stopped") supervisor.state = { phase: "restarting", mode: null, pid: null };
      return { kind };
    },
    workStatus: async () => ({ busyThreads: overrides.busyThreads ?? 2 }),
    detachAndRelease: overrides.detaches ?? (async () => true),
    stop: async () => {
      hostStopCalls += 1;
    },
  };

  const powerGuard = { releaseAll() {} } as unknown as DesktopPowerGuard;

  const platform = overrides.platform ?? "darwin";
  const ownPid = overrides.ownPid ?? 1000;
  const mainQuit = createMainQuit({
    app,
    dialog,
    platform,
    onSignal: () => {},
    classifyMacTccQuit: (event) =>
      classifyMacTccQuitEvent(event, {
        platform,
        ownPid,
        ...(overrides.resolveProcessIdentity ? { resolveProcessIdentity: overrides.resolveProcessIdentity } : {}),
        permissionGuideOpen: overrides.isMacTccPermissionGuideOpen?.() ?? false,
        appFocused: overrides.hasFocusedWindow?.() ?? false,
      }),
    log: (line) => logs.push(line),
    isInstalled: () => true,
    abandonSubsystems: () => {},
    supervisor: supervisor as unknown as HostSupervisor,
    appWindows: () => (overrides.executeJavaScript ? [window] : []),
    putWindowsAway,
    leavesPopups: overrides.leavesPopups ?? (async () => true),
    powerGuard,
    backgroundThrottling: { releaseAll() {} },
    updater: () => ({
      clearQuittingForUpdate() {},
      cancelHandOff: async () => {
        cancelHandOffCalls += 1;
      },
      isQuittingForUpdate: () => false,
      preservedHost: () => null,
      dispose() {},
      installOnQuitVersion: () => overrides.installOnQuitVersion ?? null,
      installOnQuit: async () => {
        installOnQuitCalls += 1;
        return true;
      },
    }),
    passkey: () => ({ dispose() {} }),
    cua: () => ({ dispose() {} }),
    shell: () => ({
      stop() {
        shellStopCalls += 1;
      },
    }),
    screenRelay: () => ({ stop() {} }),
    permissionDock: () => ({ destroy() {} }),
    browserDownloads: () => ({ dispose() {} }),
    macSnapShot: () => ({ dispose() {} }),
    localPreview: () => ({ revokeAll() {} }),
    previewManager: () => ({ destroy: async () => {} }),
  });

  mainQuit.registerBeforeQuit();

  const emitBeforeQuit = (evt: FakeQuitEvent) => {
    for (const listener of listeners.get("before-quit") ?? []) {
      listener(evt as unknown as Electron.Event);
    }
  };

  return {
    mainQuit,
    emitBeforeQuit,
    isShown: () => isShown,
    logs,
    hostUpdateStops,
    counts: () => ({
      dialogCalls,
      hostStopCalls,
      shellStopCalls,
      installOnQuitCalls,
      cancelHandOffCalls,
      quitCalls,
      exitCodes: [...exitCodes],
    }),
  };
}

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 32; i += 1) {
    await Promise.resolve();
  }
}

it("asks about the popups of websites before anything is hidden or stopped, and stays as it was when somebody cancels", async () => {
  const leaves = Promise.withResolvers<boolean>();
  const quit = createHarness({ dialogHandler: async () => ({ response: 1 }), executeJavaScript: async () => undefined, leavesPopups: () => leaves.promise });
  quit.emitBeforeQuit(makeQuitEvent());
  await flushMicrotasks();
  // Running work is asked about after them, because it can start meanwhile.
  assert.deepEqual([quit.counts().dialogCalls, quit.isShown(), quit.counts().hostStopCalls], [0, true, 0]);
  leaves.resolve(false);
  await flushMicrotasks();
  assert.deepEqual([quit.counts().dialogCalls, quit.isShown(), quit.counts().hostStopCalls, quit.counts().cancelHandOffCalls, quit.mainQuit.hasWaited()], [0, true, 0, 1, false]);
  // When GOAT stays, whatever it was to go for, nobody has agreed to leave a popup any more.
  const popup = { reveal() {}, webContents: { id: 7, isDestroyed: () => false, mainFrame: { framesInSubtree: [{ executeJavaScript: async () => true }] } } as unknown as Electron.WebContents };
  for (const going of ["quit", "update"] as const) assert.equal(await leavePopups(going, () => [popup], async () => true), true);
  quit.mainQuit.bringBack();
  assert.equal(hasLeft(7), false);
});

it("takes the windows away after the question, and stops the host once the apps in them are done", async () => {
  const stored = Promise.withResolvers<void>();
  const answer = Promise.withResolvers<{ readonly response: number }>();
  const quit = createHarness({ dialogHandler: () => answer.promise, executeJavaScript: () => stored.promise });
  quit.emitBeforeQuit(makeQuitEvent());
  await flushMicrotasks();
  assert.equal(quit.isShown(), true);
  answer.resolve({ response: 1 });
  await flushMicrotasks();
  assert.deepEqual([quit.isShown(), quit.counts().hostStopCalls, quit.mainQuit.hasWaited()], [false, 0, false]);
  stored.resolve();
  await flushMicrotasks();
  assert.deepEqual([quit.counts().hostStopCalls, quit.mainQuit.hasWaited()], [1, true]);
  quit.mainQuit.bringBack();
  assert.equal(quit.isShown(), true);
  // A host that cannot go on without GOAT keeps it, and the windows come back before the warning. An error keeps it too, and both can quit again.
  for (const [detaches, dialogs] of [[async () => false, 4], [() => Promise.reject(new Error("no answer")), 2]] as const) {
    const shown: boolean[] = [];
    const stays = createHarness({ detaches, dialogHandler: async () => { shown.push(stays.isShown()); return { response: 0 }; }, executeJavaScript: async () => undefined });
    for (let quits = 0; quits < 2; quits++) { stays.emitBeforeQuit(makeQuitEvent()); await flushMicrotasks(); }
    assert.deepEqual([shown, stays.isShown(), stays.counts().hostStopCalls, stays.counts().cancelHandOffCalls], [Array(dialogs).fill(true), true, 0, 2]);
  }
});

describe("macTccQuitFilter", () => {
  it("identifies macOS System Settings and TCC senders via 'spid' AppleEvent and explicit reasons", () => {
    const fromBundleId = classifyMacTccQuitEvent(
      { appleEvent: { attributeDescriptorForKeyword: (k: string | number) => (k === "spid" ? { int32Value: 512 } : null) } },
      {
        platform: "darwin",
        ownPid: 1000,
        resolveProcessIdentity: (pid) => (pid === 512 ? { bundleId: "com.apple.systempreferences" } : null),
      },
    );
    assert.equal(fromBundleId.isTccQuit, true);
    assert.equal(fromBundleId.source, "spid");

    const fromExtensionPath = classifyMacTccQuitEvent(
      { appleEvent: { [String(0x73706964)]: 615 } },
      {
        platform: "darwin",
        ownPid: 1000,
        resolveProcessIdentity: (pid) =>
          pid === 615
            ? {
                processPath:
                  "/System/Library/ExtensionKit/Extensions/PrivacyAndSecuritySettingsExtension.appex/Contents/MacOS/PrivacyAndSecuritySettingsExtension",
              }
            : null,
      },
    );
    assert.equal(fromExtensionPath.isTccQuit, true);
    assert.equal(fromExtensionPath.source, "spid");

    const fromTccd = classifyMacTccQuitEvent(
      { spid: 77 },
      {
        platform: "darwin",
        ownPid: 1000,
        resolveProcessIdentity: (pid) =>
          pid === 77 ? { processPath: "/System/Library/PrivateFrameworks/TCC.framework/Support/tccd" } : null,
      },
    );
    assert.equal(fromTccd.isTccQuit, true);
    assert.equal(fromTccd.source, "spid");

    const fromReason = classifyMacTccQuitEvent(
      { reason: "tcc-permission-toggle" },
      { platform: "darwin", ownPid: 1000 },
    );
    assert.equal(fromReason.isTccQuit, true);
    assert.equal(fromReason.source, "reason");

    const fromGuideBackground = classifyMacTccQuitEvent(
      {},
      { platform: "darwin", ownPid: 1000, permissionGuideOpen: true, appFocused: false },
    );
    assert.equal(fromGuideBackground.isTccQuit, true);
    assert.equal(fromGuideBackground.source, "permission-guide-background");
  });

  it("fails closed on user, Dock, Finder, self, unknown, focused, and non-macOS quits", () => {
    for (const [label, event, opts] of [
      ["non-darwin linux", { reason: "tcc-permission-toggle" }, { platform: "linux" as const }],
      ["non-darwin win32", { reason: "tcc-permission-toggle" }, { platform: "win32" as const }],
      ["self spid", { spid: 1000 }, { platform: "darwin" as const, ownPid: 1000, permissionGuideOpen: true, appFocused: false }],
      [
        "Dock spid overrides open guide",
        { spid: 222 },
        {
          platform: "darwin" as const,
          ownPid: 1000,
          permissionGuideOpen: true,
          appFocused: false,
          resolveProcessIdentity: () => ({ bundleId: "com.apple.dock" }),
        },
      ],
      [
        "Finder spid",
        { spid: 333 },
        {
          platform: "darwin" as const,
          ownPid: 1000,
          resolveProcessIdentity: () => ({ bundleId: "com.apple.finder" }),
        },
      ],
      [
        "unknown pid",
        { spid: 9999 },
        { platform: "darwin" as const, ownPid: 1000, resolveProcessIdentity: () => null },
      ],
      [
        "explicit user reason overrides open guide",
        { reason: "user" },
        { platform: "darwin" as const, ownPid: 1000, permissionGuideOpen: true, appFocused: false },
      ],
      [
        "focused app Cmd+Q while guide open",
        {},
        { platform: "darwin" as const, ownPid: 1000, permissionGuideOpen: true, appFocused: true },
      ],
    ] as const) {
      const verdict = classifyMacTccQuitEvent(event, opts);
      assert.equal(verdict.isTccQuit, false, `expected non-TCC for ${label}`);
    }
  });
});

describe("mainQuit macOS System Settings TCC quit filter", () => {
  it("skips confirmQuit modal and skips installOnQuit on macOS System Settings 'spid' quit", async () => {
    const h = createHarness({
      platform: "darwin",
      busyThreads: 3,
      resolveProcessIdentity: (pid) =>
        pid === 808 ? { processPath: "/System/Applications/System Settings.app/Contents/MacOS/System Settings" } : null,
    });

    const evt = makeQuitEvent({ appleEvent: { spid: 808 } });
    h.emitBeforeQuit(evt);
    await flushMicrotasks();

    const c = h.counts();
    assert.equal(evt.defaultPrevented, true);
    assert.equal(c.dialogCalls, 0, "TCC quit must not trap behind confirmQuit modal");
    assert.equal(c.hostStopCalls, 1);
    assert.equal(c.shellStopCalls, 1);
    assert.equal(c.installOnQuitCalls, 0, "TCC restart must not run installOnQuit");
    assert.deepEqual(c.exitCodes, [0]);
    assert.ok(h.logs.some((l) => l.includes("trigger=restart") && l.includes("phase=before-quit")));
    assert.ok(h.logs.some((l) => l.includes("phase=update-install") && l.includes("skipped:tcc")));
  });

  it("still prompts confirmQuit on normal user or Dock quit and resets state cleanly on cancel", async () => {
    let response = 2; // Cancel first, then Stop
    const h = createHarness({
      platform: "darwin",
      busyThreads: 2,
      dialogHandler: async () => ({ response }),
      resolveProcessIdentity: (pid) => (pid === 404 ? { bundleId: "com.apple.dock" } : null),
    });

    const dockQuit = makeQuitEvent({ appleEvent: { spid: 404 } });
    h.emitBeforeQuit(dockQuit);
    await flushMicrotasks();
    assert.equal(h.counts().dialogCalls, 1);
    assert.equal(h.counts().cancelHandOffCalls, 1);
    assert.equal(h.counts().hostStopCalls, 0);

    // Subsequent user quit succeeds cleanly because cancel reset quit state.
    response = 1; // Stop
    h.emitBeforeQuit(makeQuitEvent());
    await flushMicrotasks();
    assert.equal(h.counts().dialogCalls, 2);
    assert.equal(h.counts().hostStopCalls, 1);
    assert.equal(h.counts().installOnQuitCalls, 1);
    assert.deepEqual(h.counts().exitCodes, [0]);
  });

  it("preempts a pending confirmQuit modal when a macOS System Settings TCC quit arrives without corrupting state", async () => {
    let resolveModal!: (value: { readonly response: number }) => void;
    const h = createHarness({
      platform: "darwin",
      busyThreads: 2,
      dialogHandler: () =>
        new Promise((resolve) => {
          resolveModal = resolve;
        }),
      resolveProcessIdentity: (pid) => (pid === 909 ? { bundleId: "com.apple.systempreferences" } : null),
    });

    // User initiates quit -> confirmQuit modal opens and blocks.
    h.emitBeforeQuit(makeQuitEvent());
    await flushMicrotasks();
    assert.equal(h.counts().dialogCalls, 1);
    assert.equal(h.counts().hostStopCalls, 0);

    // System Settings sends TCC permission-toggle quit while modal is still open.
    h.emitBeforeQuit(makeQuitEvent({ appleEvent: { spid: 909 } }));
    await flushMicrotasks();

    assert.equal(h.counts().hostStopCalls, 1);
    assert.equal(h.counts().installOnQuitCalls, 0);
    assert.deepEqual(h.counts().exitCodes, [0]);

    // Stale modal later resolving as Cancel must NOT reset state or call cancelHandOff.
    resolveModal({ response: 2 });
    await flushMicrotasks();
    assert.equal(h.counts().cancelHandOffCalls, 0);
  });

  it("handles direct will-quit TCC event cleanly without orphaning owned host or running installOnQuit", async () => {
    const h = createHarness({ platform: "darwin", busyThreads: 1 });
    const willEvt = makeQuitEvent({ reason: "system-settings-tcc" });
    h.mainQuit.finishWillQuit(willEvt as unknown as Electron.Event);
    await flushMicrotasks();

    const c = h.counts();
    assert.equal(willEvt.defaultPrevented, true);
    assert.equal(c.hostStopCalls, 1, "direct will-quit must still stop owned host");
    assert.equal(c.shellStopCalls, 1);
    assert.equal(c.installOnQuitCalls, 0);
    assert.deepEqual(c.exitCodes, [0]);
    assert.ok(h.logs.some((l) => l.includes("trigger=restart") && l.includes("phase=will-quit")));
  });
});

describe("install on quit with an attached host", () => {
  const quit = async (h: ReturnType<typeof createHarness>) => {
    h.emitBeforeQuit(makeQuitEvent());
    const deadline = Date.now() + 5_000;
    while (h.counts().exitCodes.length === 0 && Date.now() < deadline) await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(h.counts().exitCodes, [0]);
  };

  it("stops this app's idle host first, so the quit installs app and host", async () => {
    const h = createHarness({ attached: { stop: "stopped" }, installOnQuitVersion: "1.2.0" });
    await quit(h);
    assert.deepEqual(h.hostUpdateStops, [["1.2.0", false]]);
    assert.equal(h.counts().installOnQuitCalls, 1);
  });

  for (const stop of ["busy", "refused", "none"] as const) {
    it(`keeps app and host together when the host stays (${stop}), and says so in the log`, async () => {
      const h = createHarness({ attached: { stop }, installOnQuitVersion: "1.2.0" });
      await quit(h);
      assert.equal(h.counts().installOnQuitCalls, 0);
      assert.ok(h.logs.some((line) => line.includes("kept, " + stop) && line.includes("1.2.0")));
    });
  }

  it("leaves an attached host alone when the quit installs nothing", async () => {
    const h = createHarness({ attached: { stop: "stopped" } });
    await quit(h);
    assert.deepEqual(h.hostUpdateStops, []);
    assert.equal(h.counts().installOnQuitCalls, 0);
  });
});

describe("crashpad handler cleanup on quit/update exit (P1-2)", () => {
  it("matches only chrome_crashpad_handler bound to this dataDir crashes database, handling spaces and ignoring wrappers", () => {
    const dataDir = "/Users/test user/Library/Application Support/GOAT Dev";
    const crashDir = `${dataDir}/crashes`;
    const psOutput = [
      `  100 /Applications/GOAT Dev.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --no-rate-limit --database=${crashDir} --metrics-dir=${crashDir}`,
      `  101 /Applications/GOAT Dev.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=${crashDir}`,
      `  102 /Applications/GOAT Dev.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=${crashDir}2 --metrics-dir=${crashDir}2`,
      `  103 /Applications/Other App.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=/Users/test user/Other/crashes`,
      `  104 /bin/sh -c rg chrome_crashpad_handler --database=${crashDir}`,
      ` 1000 /Applications/GOAT Dev.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=${crashDir}`,
    ].join("\n");
    assert.deepEqual(findMatchingCrashpadPids(psOutput, [crashDir], 1000), [100, 101]);
  });

  it("sweeps only stale chrome_crashpad_handler processes whose _version differs from app.getVersion()", () => {
    const dataDir = "/Users/test user/Library/Application Support/GOAT";
    const crashDir = `${dataDir}/crashes`;
    const current = "0.1.2-nightly.20261229.2";
    const psOutput = [
      // Stale previous version bound to this dataDir -> MUST sweep
      `  201 /Applications/GOAT.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --no-rate-limit --database=${crashDir} --annotation=_productName=GOAT --annotation=_version=0.1.2-nightly.20261228.1 --handshake-fd=15`,
      // Current version bound to this dataDir -> MUST keep
      `  202 /Applications/GOAT.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --no-rate-limit --database=${crashDir} --annotation=_productName=GOAT --annotation=_version=${current} --handshake-fd=18`,
      // Missing _version annotation -> fail closed, MUST keep
      `  203 /Applications/GOAT.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=${crashDir} --metrics-dir=${crashDir}`,
      // Sibling directory (crashes2) with old version -> MUST keep
      `  204 /Applications/GOAT.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=${crashDir}2 --annotation=_version=0.1.0`,
      // Different app's database with old version -> MUST keep
      `  205 /Applications/Other.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=/Users/test user/Other/crashes --annotation=_version=0.1.0`,
      // Wrapper shell command mentioning crashpad -> MUST keep
      `  206 /bin/sh -c rg chrome_crashpad_handler --database=${crashDir} --annotation=_version=0.1.0`,
      // Own PID -> MUST keep
      ` 1000 /Applications/GOAT.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --database=${crashDir} --annotation=_version=0.1.0`,
      // Another stale version with trailing args -> MUST sweep
      `  207 /Applications/GOAT.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler --annotation=_version=0.1.1 --database=${crashDir}`,
    ].join("\n");

    assert.deepEqual(findStaleCrashpadPids(psOutput, [crashDir], current, 1000), [201, 207]);
    // Blank version fails closed (sweeps nothing).
    assert.deepEqual(findStaleCrashpadPids(psOutput, [crashDir], "   ", 1000), []);
    // Non-darwin platforms no-op cleanly without spawning /bin/ps.
    assert.equal(sweepStaleMacCrashpadHandlers(dataDir, current, () => {}, "linux"), 0);
  });

  it("runs cleanupCrashpad after installOnQuit and before app.exit(0)", async () => {
    const order: string[] = [];
    const listeners = new Map<string, Array<(e: Electron.Event) => void>>();
    const app = {
      on(event: string, listener: (e: Electron.Event) => void) {
        listeners.set(event, [...(listeners.get(event) ?? []), listener]);
        return app;
      },
      quit() {
        const willEvt = makeQuitEvent();
        mainQuit.finishWillQuit(willEvt as unknown as Electron.Event);
      },
      exit(code = 0) {
        order.push(`exit:${code}`);
      },
    };
    const mainQuit = createMainQuit({
      app,
      dialog: { showMessageBox: async () => ({ response: 1, checkboxChecked: false }) } as unknown as MainQuitContext["dialog"],
      platform: "darwin",
      onSignal: () => {},
      log: () => {},
      isInstalled: () => true,
      abandonSubsystems: () => {},
      supervisor: { state: { phase: "ready", mode: "owned", pid: 4242 }, workStatus: async () => ({ busyThreads: 0 }), detachAndRelease: async () => true, stop: async () => {} } as unknown as HostSupervisor,
      dataDir: "/tmp/goat-test-dir",
      appWindows: () => [],
      putWindowsAway,
      leavesPopups: async () => true,
      powerGuard: { releaseAll() {} } as unknown as DesktopPowerGuard,
      backgroundThrottling: { releaseAll() {} },
      updater: () => ({
        clearQuittingForUpdate() {},
        cancelHandOff: async () => {},
        isQuittingForUpdate: () => false,
        preservedHost: () => null,
        dispose() { order.push("updater-dispose"); },
        installOnQuitVersion: () => "1.2.3",
        installOnQuit: async () => { order.push("installOnQuit"); return true; },
      }),
      passkey: () => ({ dispose() {} }),
      cua: () => ({ dispose() {} }),
      shell: () => ({ stop() {} }),
      screenRelay: () => ({ stop() {} }),
      permissionDock: () => ({ destroy() {} }),
      browserDownloads: () => ({ dispose() {} }),
      macSnapShot: () => ({ dispose() {} }),
      localPreview: () => ({ revokeAll() {} }),
      previewManager: () => ({ destroy: async () => {} }),
      cleanupCrashpad: () => { order.push("cleanupCrashpad"); },
    });
    mainQuit.finishWillQuit(makeQuitEvent() as unknown as Electron.Event);
    await flushMicrotasks();
    assert.deepEqual(order, ["installOnQuit", "updater-dispose", "cleanupCrashpad", "exit:0"]);
  });
});
