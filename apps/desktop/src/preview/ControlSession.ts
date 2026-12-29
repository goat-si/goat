// The browser control session of a preview guest: GOAT v1 apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2,
// adapted to plain TypeScript (no Effect; lane P3-B plan D1/D2, Revision A1 P1-3):
// - BrowserControlSession :258-271, detachControlSession :742-755, releaseControlSession :757-768,
//   ensureControlSession :770-929 without the Page.screencastFrame recording fan-out (:811-844, slice 2),
// - leaveBusyPage :1856-1866, openDevTools hand-off :1957-1972,
// - restoreControlSession :2258-2302 and recoverDetachedControlSession :2304-2324 without the server relay
//   (browserHost.attach / loadFailed: no DesktopBrowserHost in GOAT 2 yet).
// v1's SynchronizedRef over the session map is one AsyncLock here: ensure, detach and recover queue behind each
// other exactly as they did on the ref's semaphore. Screencast.ts (slice 2) builds on this module.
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
  /** Who may turn Target.setAutoAttach on and off for this debugger: observation, screenshots and recordings share it. */
  readonly autoAttach: AutoAttachCoordinator;
  readonly onMessage: (
    event: Electron.Event,
    method: string,
    params: Record<string, unknown>,
  ) => void;
  /** v1 Scope.close(control.scope): runs the session's finalizer once. */
  readonly close: () => void;
}

export type ControlSessions = ReturnType<typeof createControlSessions>;

export const createControlSessions = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  /**
   * A tab whose guest must keep running while hidden (an agent owns or drives it, or its page shows a dialog): it is
   * never throttled or frozen here, and its debugger comes back at once after a detach.
   */
  readonly mustStayAwake?: (tabId: string) => boolean;
}) => {
  const { port, store } = deps;
  const mustStayAwake = (tabId: string | null): boolean => tabId !== null && deps.mustStayAwake?.(tabId) === true;
  const sessions = new Map<number, BrowserControlSession>();
  const lifecycle = new Map<number, { hidden: boolean; frozen: boolean; pending: boolean }>();
  const lock = new AsyncLock();
  /** Guests whose renderer process died and is not back yet: a debugger attached now would never answer. */
  const goneRenderers = new Set<number>();
  const assertRendererAlive = (webContentsId: number): void => {
    if (!goneRenderers.has(webContentsId)) return;
    throw new PreviewOperationError({ operation: "ensureControlSession", webContentsId, cause: new Error("the renderer process is gone") });
  };

  /**
   * The guest's renderer died (RendererCrashRecovery.ts). Its session is dropped in this turn, outside the lock: a
   * command that waits for the dead renderer may hold the lock, and only the detach makes it answer.
   */
  const rendererGone = (wc: Electron.WebContents): void => {
    goneRenderers.add(wc.id);
    const control = sessions.get(wc.id);
    sessions.delete(wc.id);
    lifecycle.delete(wc.id);
    control?.close();
    try {
      // A session that was still being opened.
      if (!wc.isDestroyed() && wc.debugger.isAttached()) wc.debugger.detach();
    } catch {
      // The guest went away with its renderer.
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

  // Closes a session already removed from the map. (The server can only drive a tab while the desktop holds
  // its debugger: v1 detached the relay here; GOAT 2 has no relay yet.)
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
      const wcDebugger = wc.debugger;
      let closed = false;
      // Console eviction leaves strong debugger handles; release the group because we keep only text.
      // v1 drained a sliding queue of one with a single worker; this is the same: at most one release in
      // flight and one more queued behind it.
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
              // v1 ignored a failed release (attemptPromise(...).pipe(Effect.ignore)).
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
      // Electron emits `detach` when Chromium closes the debugger session on its
      // own. The cached session would then fail every command until the webview
      // is replaced.
      let dropped = false;
      const onDetach = () => {
        navigation.close();
        autoAttach.reset();
        dropped = true;
        void recoverDetachedControlSession(wc, control);
      };
      // The listener comes off before detach() so a detach this manager requested
      // never looks like a dropped one. A dropped session has nothing left to
      // detach: `wc.debugger` is shared, so detaching here would hit a successor.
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
          // v1: attempt({ operation: "detachControlSession" }).pipe(Effect.ignore).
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

  // The scheme is read after the session attaches so a concurrent color-scheme change is not
  // overwritten with a stale snapshot. Failures are ignored (v1).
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
      // v1 restoreControlSession: (effect) => effect.pipe(Effect.ignore).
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
      // v1: (recover) => Effect.ignore(recover).
    }
  };

  /**
   * v1 leaveBusyPage: before a navigation, end a script that holds the page (1 s probe). deadlineAt (P3-S): a
   * script is never ended once the caller's deadline has passed.
   */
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

  /** Throttles and freezes a guest that is still hidden, once nothing keeps it awake any more. */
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

  /** v1 openDevTools: DevTools needs the debugger, so the session steps aside until DevTools closes. */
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
    /** Test and Screencast (slice 2) access: the live session of a guest, if any. */
    get: (webContentsId: number) => sessions.get(webContentsId),
  };
};
