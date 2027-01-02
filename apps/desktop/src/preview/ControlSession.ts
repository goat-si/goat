import { debuggerThatMarksInput } from "./cdpInput.ts";
import { mediaFeaturesFor } from "./EmulatedMedia.ts";
import { AsyncLock } from "./asyncLock.ts";
import { autoAttachCoordinatorFor, type AutoAttachCoordinator, type AutoAttachDebuggee } from "./AutoAttachCoordinator.ts";
import { deadlineClock } from "./automation/AutomationPort.ts";
import {
  attempt,
  attemptPromise,
  PreviewAutomationDebuggerAttachedError,
  PreviewAutomationDevToolsOpenError,
  PreviewOperationError,
} from "./ManagerErrors.ts";
import * as PreviewNavigation from "./previewNavigation.ts";
import type { DesktopPreviewColorScheme } from "./previewContracts.ts";
import type { PreviewPort } from "./previewPort.ts";
import type { TabStore } from "./TabLife.ts";

export interface BrowserControlSession {
  readonly webContentsId: number;
  // Retain the attached Debugger to prevent GC crashes (electron/electron#53376); wc.debugger throws after destruction.
  readonly debugger: Electron.Debugger;
  readonly navigation: ReturnType<typeof PreviewNavigation.makeNavigationProbe>;
  readonly autoAttach: AutoAttachCoordinator;
  readonly onMessage: (
    event: Electron.Event,
    method: string,
    params: Record<string, unknown>,
  ) => void;
  readonly close: () => void;
}

export type ControlSessions = ReturnType<typeof createControlSessions>;

export const createControlSessions = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  readonly mustStayAwake?: (tabId: string) => boolean;
}) => {
  const { port, store } = deps;
  const mustStayAwake = (tabId: string | null): boolean => tabId !== null && deps.mustStayAwake?.(tabId) === true;
  const sessions = new Map<number, BrowserControlSession>();
  const lifecycle = new Map<number, { hidden: boolean; frozen: boolean; pending: boolean }>();
  const lock = new AsyncLock();
  const goneRenderers = new Set<number>();
  const assertRendererAlive = (webContentsId: number): void => {
    if (!goneRenderers.has(webContentsId)) return;
    throw new PreviewOperationError({ operation: "ensureControlSession", webContentsId, cause: new Error("the renderer process is gone") });
  };

  // Drops outside `lock` so a pending CDP command waiting on the dead renderer unblocks on detach.
  const rendererGone = (wc: Electron.WebContents): void => {
    goneRenderers.add(wc.id);
    const control = sessions.get(wc.id);
    sessions.delete(wc.id);
    lifecycle.delete(wc.id);
    control?.close();
    try {
      if (!wc.isDestroyed() && wc.debugger.isAttached()) wc.debugger.detach();
    } catch {
    }
  };
  const rendererBack = (webContentsId: number): void => {
    goneRenderers.delete(webContentsId);
  };

  const resumeLocked = async (wc: Electron.WebContents): Promise<void> => {
    const state = lifecycle.get(wc.id);
    const control = sessions.get(wc.id);
    if (!state?.frozen || !control) return;
    try {
      await control.debugger.sendCommand("Page.setWebLifecycleState", { state: "active" });
      state.frozen = false;
    } catch { /* unsupported or destroyed */ }
  };
  const resumeIfFrozen = (wc: Electron.WebContents): Promise<void> => lock.run(() => resumeLocked(wc));
  /** Resumes a frozen guest and throws when it stays frozen: agent input and capture must not reach a frozen page. */
  const wake = (wc: Electron.WebContents): Promise<void> =>
    lock.run(async () => {
      await resumeLocked(wc);
      if (lifecycle.get(wc.id)?.frozen === true) {
        throw new PreviewOperationError({ operation: "wakeGuest", webContentsId: wc.id, cause: new Error("the page stayed frozen") });
      }
    });

  const releaseControlSession = (control: BrowserControlSession): void => {
    control.close();
  };

  const detachControlSession = async (webContentsId: number): Promise<void> => {
    const control = await lock.run(() => {
      const current = sessions.get(webContentsId);
      sessions.delete(webContentsId);
      lifecycle.delete(webContentsId);
      return current;
    });
    if (control) releaseControlSession(control);
  };

  const ensureControlSession = (wc: Electron.WebContents): Promise<BrowserControlSession> =>
    lock.run(async () => {
      const existing = sessions.get(wc.id);
      if (existing) { await resumeLocked(wc); return existing; }
      if (wc.isDestroyed()) {
        throw new PreviewOperationError({
          operation: "ensureControlSession",
          webContentsId: wc.id,
          cause: new Error("WebContents was destroyed"),
        });
      }
      assertRendererAlive(wc.id);
      if (wc.isDevToolsOpened()) {
        throw new PreviewAutomationDevToolsOpenError({ webContentsId: wc.id });
      }
      if (wc.debugger.isAttached()) {
        throw new PreviewAutomationDebuggerAttachedError({ webContentsId: wc.id });
      }
      const webContentsId = wc.id;
      const wcDebugger = debuggerThatMarksInput(wc);
      let closed = false;
      // Console eviction retains strong debugger handles; coalesce releases to at most one in-flight + one queued.
      let releaseInFlight = false;
      let releaseQueued = false;
      const releaseConsoleObjects = (): void => {
        if (closed) return;
        if (releaseInFlight) {
          releaseQueued = true;
          return;
        }
        releaseInFlight = true;
        void (async () => {
          do {
            releaseQueued = false;
            try {
              await wcDebugger.sendCommand("Runtime.releaseObjectGroup", { objectGroup: "console" });
            } catch {
            }
          } while (releaseQueued && !closed);
          releaseInFlight = false;
        })();
      };
      const navigation = PreviewNavigation.makeNavigationProbe(wcDebugger);
      const autoAttach = autoAttachCoordinatorFor(wcDebugger as unknown as AutoAttachDebuggee);
      const onMessage: BrowserControlSession["onMessage"] = (_event, method) => {
        navigation.observe(method);
        if (method === "Runtime.consoleAPICalled" || method === "Runtime.exceptionThrown") {
          releaseConsoleObjects();
        }
      };
      let dropped = false;
      const onDetach = () => {
        navigation.close();
        autoAttach.reset();
        dropped = true;
        void recoverDetachedControlSession(wc, control);
      };
      // Remove listeners before detach() so requested detaches aren't treated as drops, and skip detaching a dropped shared debugger.
      const close = () => {
        if (closed) return;
        closed = true;
        try {
          navigation.close();
          autoAttach.reset();
          wcDebugger.off("message", onMessage);
          wcDebugger.off("detach", onDetach);
          if (!dropped && wcDebugger.isAttached()) wcDebugger.detach();
        } catch {
        }
      };
      const control: BrowserControlSession = {
        webContentsId,
        debugger: wcDebugger,
        navigation,
        autoAttach,
        onMessage,
        close,
      };
      try {
        attempt({ operation: "attachDebuggerListeners", webContentsId }, () => {
          wcDebugger.on("message", onMessage);
          wcDebugger.on("detach", onDetach);
          wcDebugger.attach("1.3");
          void wcDebugger.sendCommand("Page.enable").catch(() => undefined);
        });
        // Set an opaque base before first paint or background-less dark pages retain white-on-white text.
        await attemptPromise({ operation: "initializeDebugger.defaultBackground", webContentsId }, () =>
          wcDebugger.sendCommand("Emulation.setDefaultBackgroundColorOverride", {
            color: { r: 255, g: 255, b: 255, a: 1 },
          }),
        );
        assertRendererAlive(webContentsId);
      } catch (error) {
        close();
        throw error;
      }
      sessions.set(webContentsId, control);
      const state = lifecycle.get(webContentsId);
      if (state) { state.pending = false; state.frozen = false; }
      return control;
    });

  const sendColorScheme = (
    tabId: string,
    wc: Electron.WebContents,
    control: BrowserControlSession,
    colorScheme: DesktopPreviewColorScheme,
  ) =>
    attemptPromise({ operation: "applyColorScheme", tabId, webContentsId: wc.id }, () =>
      // The agent's tab.emulate media (if any) composes with the preview theme: setEmulatedMedia replaces every feature.
      control.debugger.sendCommand("Emulation.setEmulatedMedia", { features: mediaFeaturesFor(wc.id, colorScheme) }),
    );

  // Read the scheme after attaching so a concurrent color-scheme change is not overwritten with a stale snapshot.
  const restoreControlSession = async (tabId: string, wc: Electron.WebContents): Promise<void> => {
    try {
      const beforeAttach = store.get().get(tabId);
      if (beforeAttach?.webContentsId !== wc.id) return;
      const control = await ensureControlSession(wc);
      const afterAttach = store.get().get(tabId);
      if (afterAttach?.webContentsId !== wc.id) {
        await detachControlSession(wc.id);
        return;
      }
      if (afterAttach.colorScheme !== "system") {
        await sendColorScheme(tabId, wc, control, afterAttach.colorScheme);
      }
    } catch {
    }
  };

  const restoreControlSessionBounded = async (tabId: string, wc: Electron.WebContents, timeoutMs = 1_500): Promise<void> => {
    let timer: unknown;
    try {
      await Promise.race([
        restoreControlSession(tabId, wc),
        new Promise<void>((resolve) => {
          timer = port.setTimeout(resolve, timeoutMs);
        }),
      ]);
    } finally {
      if (timer !== undefined) port.clearTimeout(timer);
    }
  };

  const applyColorScheme = async (tabId: string, wc: Electron.WebContents): Promise<void> => {
    try {
      if (wc.isDestroyed() || lifecycle.get(wc.id)?.pending) return;
      const beforeAttach = store.get().get(tabId);
      if (beforeAttach?.webContentsId !== wc.id) return;
      const control = sessions.get(wc.id) ?? (await ensureControlSession(wc));
      const afterAttach = store.get().get(tabId);
      if (afterAttach?.webContentsId !== wc.id) return;
      await sendColorScheme(tabId, wc, control, afterAttach.colorScheme);
    } catch {
      // DevTools open, guest destroyed, or debugger unavailable; restoreControlSession re-applies on recovery.
    }
  };

  // Only the session that saw the detach is replaced: by the time the event is
  // handled the guest may already hold a newer one, which must stay.
  const recoverDetachedControlSession = async (
    wc: Electron.WebContents,
    detached: BrowserControlSession,
  ): Promise<void> => {
    try {
      const result = await lock.run(() => {
        if (sessions.get(wc.id) !== detached) return "superseded";
        sessions.delete(wc.id);
        const tabId = store.tabIdForWebContents(wc.id);
        const state = lifecycle.get(wc.id);
        const tab = tabId === null ? undefined : store.get().get(tabId);
        if (state) state.frozen = false;
        if (state?.hidden && tab?.controller === "none" && !tab.capturing && !mustStayAwake(tabId)) {
          state.pending = true;
          return "pending";
        }
        return "restore";
      });
      if (result === "superseded") return;
      releaseControlSession(detached);
      if (result === "pending") return;
      if (wc.isDestroyed()) return;
      const tabId = store.tabIdForWebContents(wc.id);
      if (tabId === null) return;
      await restoreControlSession(tabId, wc);
    } catch {
    }
  };

  const leaveBusyPage = async (wc: Electron.WebContents, deadlineAt?: number): Promise<void> => {
    await resumeIfFrozen(wc);
    await (sessions
      .get(wc.id)
      ?.navigation.beforeNavigation(
        () => !wc.isDestroyed() && port.fromId(wc.id) === wc,
        () => deadlineAt === undefined || deadlineClock() < deadlineAt,
      ) ?? Promise.resolve());
  };

  const setTabHidden = async (tabId: string, wc: Electron.WebContents, hidden: boolean): Promise<void> => {
    const restore = await lock.run(async () => {
      const state = lifecycle.get(wc.id) ?? { hidden: false, frozen: false, pending: false };
      lifecycle.set(wc.id, state);
      state.hidden = hidden;
      if (!hidden) {
        if (state.pending) return true;
        await resumeLocked(wc);
        return false;
      }
      const tab = store.get().get(tabId);
      const control = sessions.get(wc.id);
      if (state.frozen || wc.isDestroyed() || !control || !control.debugger.isAttached() ||
          tab?.webContentsId !== wc.id || tab.controller !== "none" || tab.capturing || tab.audible ||
          wc.isCurrentlyAudible() || tab.downloading || tab.pictureInPicture || tab.navStatus.kind === "Loading" ||
          wc.isLoadingMainFrame() || mustStayAwake(tabId)) return false;
      try {
        await control.debugger.sendCommand("Page.setWebLifecycleState", { state: "frozen" });
        state.frozen = true;
        void control.debugger.sendCommand("Memory.purgeMemory").catch(() => undefined);
      } catch { /* unsupported or destroyed */ }
      return false;
    });
    if (restore) await restoreControlSession(tabId, wc);
  };

  const settleHidden = (tabId: string, wc: Electron.WebContents): void => {
    if (wc.isDestroyed() || lifecycle.get(wc.id)?.hidden !== true || mustStayAwake(tabId) || store.get().get(tabId)?.capturing === true) return;
    try { wc.setBackgroundThrottling?.(true); } catch { /* guest was destroyed */ }
    void setTabHidden(tabId, wc, true);
  };

  const attachGuestLifecycle = (tabId: string, wc: Electron.WebContents, getMainWindow: () => Electron.BrowserWindow | undefined): (() => void) => {
    const win = getMainWindow();
    let disposed = false;
    let revision = 0;
    const hide = () => {
      if (disposed || wc.isDestroyed()) return;
      if ((store.get().get(tabId)?.capturing ?? false) === false && !mustStayAwake(tabId)) {
        try { wc.setBackgroundThrottling?.(true); } catch { /* guest was destroyed */ }
      }
      void setTabHidden(tabId, wc, true);
    };
    const show = () => { revision++; if (disposed === false && wc.isDestroyed() === false) void setTabHidden(tabId, wc, false); };
    const blur = () => {
      const current = ++revision;
      const session = sessions.get(wc.id);
      if (disposed || wc.isDestroyed() || session === undefined) return;
      void (async () => {
        try {
          const result = await session.debugger.sendCommand("Runtime.evaluate", { expression: "document.visibilityState", returnByValue: true });
          if (disposed === false && current === revision && sessions.get(wc.id) === session && result?.result?.value === "hidden") hide();
        } catch { /* session detached or guest destroyed */ }
      })();
    };
    wc.on("focus", show);
    wc.on("blur", blur);
    const listening = win && win.isDestroyed() === false && typeof win.on === "function" && typeof win.off === "function";
    if (listening) {
      win.on("hide", hide); win.on("minimize", hide);
      win.on("show", show); win.on("restore", show);
    }
    return () => {
      disposed = true; revision++;
      wc.off("focus", show); wc.off("blur", blur);
      if (listening) {
        win.off("hide", hide); win.off("minimize", hide);
        win.off("show", show); win.off("restore", show);
      }
    };
  };

  const openDevTools = async (tabId: string, wc: Electron.WebContents): Promise<void> => {
    if (wc.isDevToolsOpened()) {
      attempt({ operation: "openDevTools.focus", tabId, webContentsId: wc.id }, () =>
        wc.devToolsWebContents?.focus(),
      );
      return;
    }
    await detachControlSession(wc.id);
    attempt({ operation: "openDevTools", tabId, webContentsId: wc.id }, () => {
      wc.once("devtools-closed", () => {
        if (!wc.isDestroyed()) void restoreControlSession(tabId, wc);
      });
      wc.openDevTools({ mode: "detach" });
    });
  };

  return {
    ensureControlSession,
    detachControlSession,
    restoreControlSession,
    restoreControlSessionBounded,
    applyColorScheme,
    leaveBusyPage,
    openDevTools,
    setTabHidden,
    settleHidden,
    attachGuestLifecycle,
    resumeIfFrozen,
    wake,
    rendererGone,
    rendererBack,
    get: (webContentsId: number) => sessions.get(webContentsId),
  };
};
