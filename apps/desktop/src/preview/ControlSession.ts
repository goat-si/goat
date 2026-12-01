// The browser control session of a preview guest: GOAT v1 apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2,
// adapted to plain TypeScript (no Effect; lane P3-B plan D1/D2, Revision A1 P1-3):
// - BrowserControlSession :258-271, detachControlSession :742-755, releaseControlSession :757-768,
//   ensureControlSession :770-929 without the Page.screencastFrame recording fan-out (:811-844, slice 2),
// - leaveBusyPage :1856-1866, openDevTools hand-off :1957-1972,
// - restoreControlSession :2258-2302 and recoverDetachedControlSession :2304-2324 without the server relay
//   (browserHost.attach / loadFailed: no DesktopBrowserHost in GOAT 2 yet).
// v1's SynchronizedRef over the session map is one AsyncLock here: ensure, detach and recover queue behind each
// other exactly as they did on the ref's semaphore. Screencast.ts (slice 2) builds on this module.
import { AsyncLock } from "./asyncLock.ts";
import { deadlineClock } from "./automation/AutomationPort.ts";
import {
  attempt,
  attemptPromise,
  PreviewAutomationDebuggerAttachedError,
  PreviewAutomationDevToolsOpenError,
  PreviewOperationError,
} from "./ManagerErrors.ts";
import * as PreviewNavigation from "./previewNavigation.ts";
import type { PreviewPort } from "./previewPort.ts";
import type { TabStore } from "./TabLife.ts";

export interface BrowserControlSession {
  readonly webContentsId: number;
  // Retain the attached Debugger to prevent GC crashes (electron/electron#53376); wc.debugger throws after destruction.
  readonly debugger: Electron.Debugger;
  readonly navigation: ReturnType<typeof PreviewNavigation.makeNavigationProbe>;
  readonly onMessage: (
    event: Electron.Event,
    method: string,
    params: Record<string, unknown>,
  ) => void;
  /** v1 Scope.close(control.scope): runs the session's finalizer once. */
  readonly close: () => void;
}

export type ControlSessions = ReturnType<typeof createControlSessions>;

export const createControlSessions = (deps: { readonly port: PreviewPort; readonly store: TabStore }) => {
  const { port, store } = deps;
  const sessions = new Map<number, BrowserControlSession>();
  const lock = new AsyncLock();

  // Closes a session already removed from the map. (The server can only drive a tab while the desktop holds
  // its debugger: v1 detached the relay here; GOAT 2 has no relay yet.)
  const releaseControlSession = (control: BrowserControlSession): void => {
    control.close();
  };

  const detachControlSession = async (webContentsId: number): Promise<void> => {
    const control = await lock.run(() => {
      const current = sessions.get(webContentsId);
      sessions.delete(webContentsId);
      return current;
    });
    if (control) releaseControlSession(control);
  };

  const ensureControlSession = (wc: Electron.WebContents): Promise<BrowserControlSession> =>
    lock.run(async () => {
      const existing = sessions.get(wc.id);
      if (existing) return existing;
      if (wc.isDestroyed()) {
        throw new PreviewOperationError({
          operation: "ensureControlSession",
          webContentsId: wc.id,
          cause: new Error("WebContents was destroyed"),
        });
      }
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
      } catch (error) {
        close();
        throw error;
      }
      sessions.set(webContentsId, control);
      return control;
    });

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
        await attemptPromise({ operation: "applyColorScheme", tabId, webContentsId: wc.id }, () =>
          control.debugger.sendCommand("Emulation.setEmulatedMedia", {
            features: [
              {
                name: "prefers-color-scheme",
                value: afterAttach.colorScheme,
              },
            ],
          }),
        );
      }
    } catch {
      // v1 restoreControlSession: (effect) => effect.pipe(Effect.ignore).
    }
  };

  // Only the session that saw the detach is replaced: by the time the event is
  // handled the guest may already hold a newer one, which must stay.
  const recoverDetachedControlSession = async (
    wc: Electron.WebContents,
    detached: BrowserControlSession,
  ): Promise<void> => {
    try {
      const removed = await lock.run(() => {
        if (sessions.get(wc.id) !== detached) return false;
        sessions.delete(wc.id);
        return true;
      });
      if (!removed) return;
      releaseControlSession(detached);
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
  const leaveBusyPage = (wc: Electron.WebContents, deadlineAt?: number): Promise<void> =>
    sessions
      .get(wc.id)
      ?.navigation.beforeNavigation(
        () => !wc.isDestroyed() && port.fromId(wc.id) === wc,
        () => deadlineAt === undefined || deadlineClock() < deadlineAt,
      ) ?? Promise.resolve();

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
    leaveBusyPage,
    openDevTools,
    /** Test and Screencast (slice 2) access: the live session of a guest, if any. */
    get: (webContentsId: number) => sessions.get(webContentsId),
  };
};
