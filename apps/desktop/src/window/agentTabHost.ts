// Main-process controller that guarantees a live renderer with an active Goat2BrowserHost agent-tab
// listener before openAgentTab dispatches IPC (#7090). When zero desktop windows are open, it single-flight
// creates a hidden, non-focus-stealing background BrowserWindow (show: false) and waits bounded by
// deadlineAt / readyTimeoutMs. If a window cannot be created or exits before becoming ready, it fails fast
// with a definite refusal (nothingSent: true) instead of hanging openWaitMs -> unknown_outcome.
import { deadlineClock, onRelayRequestCancelled, relayDeadlinePassed } from "../preview/automation/AutomationPort.ts";
import type { AgentTabRendererReadyResult } from "../preview/automation/AutomationPortsContract.ts";

/** Bounded wait for a hidden/loading renderer window to mount Goat2BrowserHost (strictly below openWaitMs=30s). */
export const DEFAULT_AGENT_TAB_RENDERER_READY_TIMEOUT_MS = 15_000;
/**
 * Reply headroom reserved before a relayed request's deadlineAt so a refusal always reaches the host's
 * TabRelay before its own timeout converts an already-written request into NoAnswer -> unknown_outcome (#7090).
 */
export const AGENT_TAB_READY_DEADLINE_HEADROOM_MS = 500;

export interface AgentTabHostWebContentsLike {
  readonly id: number;
  isDestroyed(): boolean;
  getURL(): string;
  isCrashed?(): boolean;
  once(event: "destroyed", listener: () => void): unknown;
  on(event: "render-process-gone", listener: (event: unknown, details?: { readonly reason?: string; readonly exitCode?: number }) => void): unknown;
  on(
    event: "did-fail-load",
    listener: (
      event: unknown,
      errorCode: number,
      errorDescription: string,
      validatedURL: string,
      isMainFrame: boolean,
    ) => void,
  ): unknown;
  off?(event: "destroyed" | "render-process-gone" | "did-fail-load", listener: (...args: any[]) => void): unknown;
  removeListener?(event: "destroyed" | "render-process-gone" | "did-fail-load", listener: (...args: any[]) => void): unknown;
}

export interface AgentTabHostWindowLike {
  readonly id?: number;
  isDestroyed(): boolean;
  readonly webContents: AgentTabHostWebContentsLike;
  once(event: "closed", listener: () => void): unknown;
  off?(event: "closed", listener: () => void): unknown;
  removeListener?(event: "closed", listener: () => void): unknown;
}

export interface AgentTabHostDeps<W extends AgentTabHostWindowLike = AgentTabHostWindowLike> {
  readonly liveAppWindows: () => readonly W[];
  readonly isAppUrl: (url: string | undefined) => boolean;
  readonly createHiddenWindow: () => W | null;
  readonly isSubsystemsInstalled: () => boolean;
  readonly isQuitting?: () => boolean;
  readonly isRetryableLoadFailure?: (input: {
    readonly errorCode: number;
    readonly validatedUrl: string;
    readonly isMainFrame: boolean;
  }) => boolean;
  readonly acquireUnthrottleHold?: (reason: string) => () => void;
  readonly onAvailabilityChange?: (available: boolean) => void;
  readonly log: (line: string) => void;
  readonly readyTimeoutMs?: number;
  readonly deadlineHeadroomMs?: number;
  readonly now?: () => number;
  readonly isRequestCancelled?: (requestId: string, deadlineAt?: number) => boolean;
  readonly onRequestCancelled?: (requestId: string, listener: () => void) => () => void;
  readonly setTimer?: (run: () => void, ms: number) => unknown;
  readonly clearTimer?: (handle: unknown) => void;
}

function removeEventListener(
  target: { off?(event: any, listener: any): unknown; removeListener?(event: any, listener: any): unknown },
  event: string,
  listener: (...args: any[]) => void,
): void {
  try {
    if (typeof target.off === "function") target.off(event, listener);
    else if (typeof target.removeListener === "function") target.removeListener(event, listener);
  } catch {
    // Target may already be destroyed.
  }
}

const notReady = (
  reason: "unavailable" | "expired" | "disconnected",
  diagnostic: string,
): AgentTabRendererReadyResult => ({ ok: false, reason, diagnostic });

export type AgentTabHost = ReturnType<typeof createAgentTabHost>;

export function createAgentTabHost<W extends AgentTabHostWindowLike>(deps: AgentTabHostDeps<W>) {
  const readyTimeoutMs = Math.max(50, deps.readyTimeoutMs ?? DEFAULT_AGENT_TAB_RENDERER_READY_TIMEOUT_MS);
  const deadlineHeadroomMs = Math.max(0, deps.deadlineHeadroomMs ?? AGENT_TAB_READY_DEADLINE_HEADROOM_MS);
  const now = deps.now ?? deadlineClock;
  const isRequestCancelled = deps.isRequestCancelled ?? relayDeadlinePassed;
  const onRequestCancelled = deps.onRequestCancelled ?? onRelayRequestCancelled;
  const setTimer = deps.setTimer ?? ((run: () => void, ms: number) => setTimeout(run, ms));
  const clearTimer = deps.clearTimer ?? ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>));

  const readyContents = new Set<AgentTabHostWebContentsLike>();
  const bootstrappedWindows = new WeakSet<W>();
  const waiters = new Set<(result: AgentTabRendererReadyResult) => void>();
  let quitting = false;
  let disposed = false;
  let bootstrapBlocked = false;
  let lastReportedAvailable: boolean | null = null;

  const isContentsReady = (contents: AgentTabHostWebContentsLike): boolean => {
    try {
      if (contents.isDestroyed()) return false;
      if (contents.isCrashed?.() === true) return false;
      return deps.isAppUrl(contents.getURL());
    } catch {
      return false;
    }
  };

  const hasReadyRenderer = (): boolean => {
    for (const contents of [...readyContents]) {
      if (contents.isDestroyed()) {
        readyContents.delete(contents);
      }
    }
    for (const win of deps.liveAppWindows()) {
      if (win.isDestroyed()) continue;
      if (readyContents.has(win.webContents) && isContentsReady(win.webContents)) return true;
    }
    return false;
  };

  const isQuittingNow = (): boolean => quitting || deps.isQuitting?.() === true;

  const canHostTabs = (): boolean => {
    if (disposed || isQuittingNow() || !deps.isSubsystemsInstalled()) return false;
    return hasReadyRenderer() || !bootstrapBlocked;
  };

  const syncAvailability = (): void => {
    const available = canHostTabs();
    if (lastReportedAvailable === available) return;
    lastReportedAvailable = available;
    deps.onAvailabilityChange?.(available);
  };

  const settleAllWaiters = (result: AgentTabRendererReadyResult): void => {
    for (const settle of [...waiters]) {
      waiters.delete(settle);
      settle(result);
    }
  };

  const findLoadingWindow = (): W | undefined => {
    for (const win of deps.liveAppWindows()) {
      if (win.isDestroyed()) continue;
      try {
        if (!win.webContents.isDestroyed() && win.webContents.isCrashed?.() !== true) return win;
      } catch {
        continue;
      }
    }
    return undefined;
  };

  return {
    onRendererReady(contents: AgentTabHostWebContentsLike, active: boolean): void {
      if (active) {
        readyContents.add(contents);
        bootstrapBlocked = false;
        syncAvailability();
        if (hasReadyRenderer()) settleAllWaiters({ ok: true });
      } else {
        readyContents.delete(contents);
        syncAvailability();
      }
    },

    onRendererGone(contents: AgentTabHostWebContentsLike): void {
      if (readyContents.delete(contents)) {
        syncAvailability();
      }
    },

    noteWindowOpened(): void {
      if (bootstrapBlocked) {
        bootstrapBlocked = false;
        syncAvailability();
      }
    },

    setQuitting(nextQuitting: boolean): void {
      quitting = nextQuitting;
      if (quitting) {
        settleAllWaiters(notReady("unavailable", "The desktop app is quitting; nothing was sent."));
      }
      syncAvailability();
    },

    hasReadyRenderer,
    canHostTabs,

    async ensureReady(input: {
      readonly requestId: string;
      readonly deadlineAt?: number;
    }): Promise<AgentTabRendererReadyResult> {
      const { requestId, deadlineAt } = input;
      if (disposed) {
        return notReady("disconnected", "The desktop automation host was disposed; nothing was sent.");
      }
      if (isRequestCancelled(requestId, deadlineAt)) {
        return notReady("expired", "The deadline passed before a desktop window was ready; nothing was sent.");
      }
      if (hasReadyRenderer()) {
        bootstrapBlocked = false;
        syncAvailability();
        return { ok: true };
      }
      if (isQuittingNow() || !deps.isSubsystemsInstalled()) {
        syncAvailability();
        return notReady("unavailable", "The desktop app cannot open a background browser window right now; nothing was sent.");
      }
      if (deadlineAt !== undefined && Math.floor(deadlineAt - now()) - deadlineHeadroomMs <= 0) {
        return notReady("expired", "The remaining deadline budget is too short to prepare a background desktop window; nothing was sent.");
      }

      let targetWin = findLoadingWindow();
      if (targetWin === undefined) {
        try {
          const created = deps.createHiddenWindow();
          if (created === null || created.isDestroyed()) {
            bootstrapBlocked = true;
            syncAvailability();
            deps.log("agent-tab host: hidden background window creation returned no live window");
            return notReady("unavailable", "The desktop app could not create a background browser window; nothing was sent.");
          }
          bootstrappedWindows.add(created);
          targetWin = created;
          deps.log(
            `agent-tab host: bootstrapped hidden background window id=${created.id ?? "unknown"} contentsId=${created.webContents.id}`,
          );
        } catch (error) {
          bootstrapBlocked = true;
          syncAvailability();
          const errorName = error instanceof Error ? error.name : "Error";
          deps.log(`agent-tab host: failed to create hidden background window error=${errorName}`);
          return notReady("unavailable", "The desktop app failed to create a background browser window; nothing was sent.");
        }
      }

      // Synchronous test fakes or fast windows may already be ready immediately after creation.
      if (hasReadyRenderer()) {
        bootstrapBlocked = false;
        syncAvailability();
        return { ok: true };
      }
      if (isRequestCancelled(requestId, deadlineAt)) {
        return notReady("expired", "The deadline passed before the desktop renderer was ready; nothing was sent.");
      }

      const remaining =
        deadlineAt === undefined
          ? readyTimeoutMs
          : Math.max(0, Math.floor(deadlineAt - now()) - deadlineHeadroomMs);
      const waitMs = Math.min(readyTimeoutMs, remaining);
      if (waitMs <= 0) {
        return notReady("expired", "The deadline passed before the desktop renderer was ready; nothing was sent.");
      }

      let releaseHold: (() => void) | undefined;
      try {
        releaseHold = deps.acquireUnthrottleHold?.("agent-tab-bootstrap");
      } catch {
        releaseHold = undefined;
      }

      const win = targetWin;
      const wc = win.webContents;
      return await new Promise<AgentTabRendererReadyResult>((resolve) => {
        let settled = false;
        let timer: unknown = undefined;
        let offCancel: (() => void) | undefined;

        const finish = (result: AgentTabRendererReadyResult) => {
          if (settled) return;
          settled = true;
          waiters.delete(onGlobalSettle);
          if (timer !== undefined) clearTimer(timer);
          offCancel?.();
          removeEventListener(win, "closed", onWindowClosed);
          removeEventListener(wc, "destroyed", onContentsDestroyed);
          removeEventListener(wc, "render-process-gone", onRenderProcessGone);
          removeEventListener(wc, "did-fail-load", onDidFailLoad);
          try {
            releaseHold?.();
          } catch {
            // Ignore cleanup failure.
          }
          resolve(result);
        };

        const onGlobalSettle = (result: AgentTabRendererReadyResult) => finish(result);
        const failUnavailable = (reasonTag: string, diagnostic: string) => {
          if (bootstrappedWindows.has(win)) {
            bootstrapBlocked = true;
            syncAvailability();
          }
          deps.log(`agent-tab host: hidden renderer unavailable before ready reason=${reasonTag} contentsId=${wc.id}`);
          finish(notReady("unavailable", diagnostic));
        };

        const onWindowClosed = () =>
          failUnavailable("window-closed", "The background desktop window closed before it was ready; nothing was sent.");
        const onContentsDestroyed = () =>
          failUnavailable("webcontents-destroyed", "The background desktop renderer exited before it was ready; nothing was sent.");
        const onRenderProcessGone = (_event: unknown, details?: { readonly reason?: string; readonly exitCode?: number }) =>
          failUnavailable(
            `render-process-gone:${details?.reason ?? "unknown"}`,
            "The background desktop renderer exited before it was ready; nothing was sent.",
          );
        const onDidFailLoad = (
          _event: unknown,
          errorCode: number,
          _errorDescription: string,
          validatedUrl: string,
          isMainFrame: boolean,
        ) => {
          if (!isMainFrame || errorCode === -3) return;
          if (deps.isRetryableLoadFailure?.({ errorCode, validatedUrl, isMainFrame }) === true) return;
          failUnavailable(
            `did-fail-load:${errorCode}`,
            "The background desktop window failed to load its browser host; nothing was sent.",
          );
        };

        waiters.add(onGlobalSettle);
        win.once("closed", onWindowClosed);
        wc.once("destroyed", onContentsDestroyed);
        wc.on("render-process-gone", onRenderProcessGone);
        wc.on("did-fail-load", onDidFailLoad);
        offCancel = onRequestCancelled(requestId, () => {
          finish(notReady("expired", "The tab request was cancelled before the desktop renderer was ready; nothing was sent."));
        });
        timer = setTimer(() => {
          if (hasReadyRenderer()) {
            bootstrapBlocked = false;
            syncAvailability();
            finish({ ok: true });
            return;
          }
          const expired = deadlineAt !== undefined && now() + deadlineHeadroomMs >= deadlineAt;
          if (!expired) {
            bootstrapBlocked = true;
            syncAvailability();
            deps.log(`agent-tab host: renderer did not become ready within ${waitMs}ms contentsId=${wc.id}`);
          }
          finish(
            expired
              ? notReady("expired", "The deadline passed while waiting for the background desktop window; nothing was sent.")
              : notReady("unavailable", "The background desktop browser host did not become ready in time; nothing was sent."),
          );
        }, waitMs);

        // Final recheck in case state changed before listeners registered.
        if (hasReadyRenderer()) {
          bootstrapBlocked = false;
          syncAvailability();
          finish({ ok: true });
        } else if (win.isDestroyed() || wc.isDestroyed() || wc.isCrashed?.() === true) {
          onWindowClosed();
        }
      });
    },

    dispose(): void {
      if (disposed) return;
      disposed = true;
      readyContents.clear();
      settleAllWaiters(notReady("disconnected", "The desktop automation host was disposed; nothing was sent."));
      syncAvailability();
    },
  };
}
