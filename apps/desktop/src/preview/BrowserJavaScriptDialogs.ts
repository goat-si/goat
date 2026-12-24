// Isolated JavaScript dialog handling for embedded <webview> guests (BD-209).
// Intercepts Electron's `-run-dialog` / `-cancel-dialogs` / `will-prevent-unload` lifecycle directly:
// Electron's default `-run-dialog` listener displays an app-modal OS sheet over the parent
// BrowserWindow and stalls navigation/agent turns. Removing it and owning `-run-dialog` /
// `-cancel-dialogs` / `will-prevent-unload` keeps background & agent tabs 100% non-blocking:
// - `alert` is auto-accepted immediately while recorded for ObservedDialog / tab logs.
// - `confirm` and `prompt` are held for `tab.dialog({ accept, promptText })`.
// - A page's beforeunload reaches Electron only as `will-prevent-unload`, answered on the spot (calling
//   `preventDefault()` leaves, anything else stays; no `-run-dialog` comes for it): agent/background tabs leave,
//   a person-owned tab asks the person Leave or Cancel through `onBeforeUnload` (#5783).

import { PREVIEW_SYNC_PROMPT_CHANNEL } from "./GuestProtocol.ts";
import { resolveDialogFrameLocation, safeDialogOriginOf } from "./dialogLocation.ts";

export type JavaScriptDialogType = "alert" | "confirm" | "prompt" | "beforeunload";

export interface JavaScriptDialogRecord {
  readonly seq: number;
  readonly type: JavaScriptDialogType;
  readonly message: string;
  readonly defaultPromptText: string;
  readonly origin: string;
  readonly url?: string;
  readonly autoAccepted: boolean;
  readonly timestamp: number;
}

export interface ObservedJavaScriptDialog {
  readonly seq: number;
  readonly type: JavaScriptDialogType;
  readonly message: string;
  readonly origin?: string;
  readonly url?: string;
}

export interface JavaScriptDialogAnswer {
  readonly accept: boolean;
  readonly promptText?: string;
}

export interface TabDialogState {
  readonly open: JavaScriptDialogRecord | null;
  readonly recentAlert: JavaScriptDialogRecord | null;
  readonly history: ReadonlyArray<JavaScriptDialogRecord>;
}

interface RunDialogInfo {
  readonly frame?: { readonly origin?: string; readonly url?: string } | null;
  readonly dialogType?: string;
  readonly messageText?: string;
  readonly defaultPromptText?: string;
}

type RunDialogCallback = (success: boolean, userInput: string) => void;

interface OpenDialog {
  readonly guest: Electron.WebContents;
  readonly dialog: JavaScriptDialogRecord;
  readonly callback: RunDialogCallback;
  readonly present?: () => void;
  settled: boolean;
  /** The agent let go of the tab while the page waited: the person gets it, wherever their focus is. */
  forPerson?: boolean;
}

interface InstalledDialogHandler {
  readonly guest: Electron.WebContents;
  readonly dispose: (options?: { readonly closing?: boolean }) => void;
  updateOptions: (options?: InstallJavaScriptDialogsOptions) => void;
}

const MAX_DIALOG_HISTORY = 16;
const MAX_QUEUED_DIALOGS = 8;
const MAX_RECENT_ALERTS = 4;
const MAX_SYNC_PROMPT_CHARS = 65_536;

function normalizeDialogType(raw: unknown): JavaScriptDialogType {
  if (raw === "confirm" || raw === "prompt" || raw === "beforeunload" || raw === "alert") {
    return raw;
  }
  return "alert";
}

function safeOriginOf(raw: string | undefined): string {
  return safeDialogOriginOf(raw);
}

function extractRunDialogArgs(args: ReadonlyArray<unknown>): { readonly info: RunDialogInfo; readonly callback: RunDialogCallback } | null {
  // Electron emits `(info, callback)` on `-run-dialog`; defensively accept `(event, info, callback)` too.
  if (typeof args[1] === "function" && typeof args[0] === "object" && args[0] !== null) {
    return { info: args[0] as RunDialogInfo, callback: args[1] as RunDialogCallback };
  }
  if (typeof args[2] === "function" && typeof args[1] === "object" && args[1] !== null) {
    return { info: args[1] as RunDialogInfo, callback: args[2] as RunDialogCallback };
  }
  return null;
}

export interface JavaScriptDialogPresentation {
  readonly webContentsId: number;
  readonly tabId?: string;
  readonly dialog: JavaScriptDialogRecord;
  readonly answer: (reply: JavaScriptDialogAnswer) => boolean;
}

/** A person-owned tab's page asks to keep its unsaved work before it is left (#5783). */
export interface BeforeUnloadRequest {
  readonly webContentsId: number;
  readonly tabId?: string;
  readonly origin: string;
}

/** Asks the person Leave or Cancel and answers right away: true leaves the page. */
export type BeforeUnloadPrompt = (request: BeforeUnloadRequest) => boolean;

export interface InstallJavaScriptDialogsOptions {
  readonly tabId?: string;
  /** Returns true when this guest is an agent/background tab (default: true when omitted). */
  readonly isAgentOrBackground?: () => boolean;
  /** Whether the agent drives this guest now, whatever has focus (default: isAgentOrBackground). Only such a tab
   * leaves a page without asking; a person's tab asks even while GOAT's toolbar or a popup has focus (#5783). */
  readonly isAgentDriven?: () => boolean;
  /** Presenter callback invoked when a person-owned tab triggers a JS dialog. */
  readonly onPersonDialog?: (presentation: JavaScriptDialogPresentation) => void;
  /** Leave/Cancel prompt for a person-owned tab's beforeunload; without one the page is kept. */
  readonly onBeforeUnload?: BeforeUnloadPrompt;
}

export type BrowserJavaScriptDialogs = ReturnType<typeof createBrowserJavaScriptDialogs>;

export function createBrowserJavaScriptDialogs(deps?: {
  readonly now?: () => number;
  readonly onDialogEvent?: (webContentsId: number, record: JavaScriptDialogRecord) => void;
  readonly onPersonDialog?: (presentation: JavaScriptDialogPresentation) => void;
  readonly onBeforeUnload?: BeforeUnloadPrompt;
  readonly onDialogsCancelled?: (webContentsId: number) => void;
}) {
  const now = deps?.now ?? Date.now;
  let nextDialogSeq = 0;
  const openDialogs = new Map<number, OpenDialog>();
  const queuedDialogs = new Map<number, OpenDialog[]>();
  const openWaiters = new Map<number, Set<(record: JavaScriptDialogRecord) => void>>();
  const closeWaiters = new Map<number, Set<() => void>>();
  const recentAlerts = new Map<number, JavaScriptDialogRecord[]>();
  /** What the browser itself refused on a page, listed with its recent alerts. */
  const notices = new Map<number, JavaScriptDialogRecord[]>();
  const dialogHistory = new Map<number, JavaScriptDialogRecord[]>();
  const installed = new Map<number, InstalledDialogHandler>();

  const notifyOpenWaiters = (guestId: number, record: JavaScriptDialogRecord): void => {
    const waiters = openWaiters.get(guestId);
    if (!waiters || waiters.size === 0) return;
    openWaiters.delete(guestId);
    for (const resolve of [...waiters]) {
      try {
        resolve(record);
      } catch {
        // Waiter errors must never disrupt dialog handling.
      }
    }
  };

  /** Wakes whoever waits for the guest's page to run again: no dialog is open, or its guest is gone. */
  const notifyCloseWaiters = (guestId: number): void => {
    const waiters = closeWaiters.get(guestId);
    if (!waiters) return;
    closeWaiters.delete(guestId);
    for (const resolve of [...waiters]) resolve();
  };

  const recordHistory = (guestId: number, record: JavaScriptDialogRecord): void => {
    let list = dialogHistory.get(guestId);
    if (!list) {
      list = [];
      dialogHistory.set(guestId, list);
    }
    list.push(record);
    if (list.length > MAX_DIALOG_HISTORY) list.shift();
  };

  const keepRecent = (lists: Map<number, JavaScriptDialogRecord[]>, guestId: number, record: JavaScriptDialogRecord): void => {
    const list = lists.get(guestId) ?? [];
    lists.set(guestId, list);
    list.push(record);
    if (list.length > MAX_RECENT_ALERTS) list.shift();
  };

  const activateOpenDialog = (guestId: number, entry: OpenDialog): void => {
    openDialogs.set(guestId, entry);
    notifyOpenWaiters(guestId, entry.dialog);
    try {
      deps?.onDialogEvent?.(guestId, entry.dialog);
    } catch {
      // Observer errors must never re-introduce blocking dialog behavior.
    }
    try {
      entry.present?.();
    } catch {
      // Keep dialog held for manual/API settlement if UI callback throws.
    }
  };

  const settleOpen = (guestId: number, accept: boolean, promptText: string, promoteNext = true): boolean => {
    const open = openDialogs.get(guestId);
    if (!open || open.settled) return false;
    open.settled = true;
    openDialogs.delete(guestId);
    try {
      open.callback(accept, accept ? promptText : "");
    } catch {
      // Guest may already be destroyed while settling its dialog callback.
    }
    if (promoteNext && !openDialogs.has(guestId)) {
      const queue = queuedDialogs.get(guestId);
      const next = queue?.shift();
      if (queue && queue.length === 0) queuedDialogs.delete(guestId);
      if (next && !next.settled) {
        activateOpenDialog(guestId, next);
      }
    }
    if (!openDialogs.has(guestId)) notifyCloseWaiters(guestId);
    return true;
  };

  const drainQueuedDialogs = (guestId: number, closing: boolean): void => {
    const queue = queuedDialogs.get(guestId);
    if (!queue) return;
    queuedDialogs.delete(guestId);
    for (const item of queue) {
      if (item.settled) continue;
      item.settled = true;
      const acceptOnClose = closing && item.dialog.type === "beforeunload";
      try {
        item.callback(acceptOnClose, "");
      } catch {
        // Ignore callback errors on closing guests.
      }
    }
  };

  const install = (
    guest: Electron.WebContents,
    installOptions?: InstallJavaScriptDialogsOptions,
  ): ((options?: { readonly closing?: boolean }) => void) => {
    const guestId = guest.id;
    const existing = installed.get(guestId);
    if (existing) {
      if (existing.guest === guest) {
        existing.updateOptions(installOptions);
        return existing.dispose;
      }
      existing.dispose({ closing: true });
    }
    let activeOptions: InstallJavaScriptDialogsOptions | undefined = installOptions;
    const isAgentOrBackground = (): boolean => activeOptions?.isAgentOrBackground?.() ?? true;
    const presentPersonDialog = (): ((presentation: JavaScriptDialogPresentation) => void) | undefined =>
      activeOptions?.onPersonDialog ?? deps?.onPersonDialog;

    const events = guest as unknown as Partial<NodeJS.EventEmitter>;
    const guestIpc = (guest as unknown as {
      readonly ipc?: Partial<Pick<Electron.IpcMain, "on" | "off" | "removeListener">>;
    }).ipc;
    // Remove Electron's default OS modal sheet handler so guest dialogs never block the parent BrowserWindow.
    if (typeof events.removeAllListeners === "function") {
      events.removeAllListeners("-run-dialog");
    }

    const currentUrl = (): string => {
      try {
        return !guest.isDestroyed() && typeof guest.getURL === "function" ? guest.getURL() : "";
      } catch {
        return "";
      }
    };
    const currentOrigin = (): string => safeOriginOf(currentUrl());

    const runDialog = (info: RunDialogInfo, callback: RunDialogCallback): void => {
      const type = normalizeDialogType(info.dialogType);
      const message = typeof info.messageText === "string" ? info.messageText : "";
      const defaultPromptText =
        type === "prompt" && typeof info.defaultPromptText === "string" ? info.defaultPromptText : "";
      const location = resolveDialogFrameLocation(info.frame, currentUrl());
      const origin = location.origin ?? "";
      const agentOrBackground = isAgentOrBackground();
      const presenter = presentPersonDialog();
      // BR-DIALOG-01: Agent/background tabs auto-accept alert so automation never stalls.
      // Person-owned tabs NEVER auto-accept confirm/prompt/beforeunload, and delegate to dialog UI when wired.
      const autoAccept = type === "alert" && (agentOrBackground || presenter === undefined);
      if (!autoAccept && openDialogs.has(guestId)) {
        const existingQueue = queuedDialogs.get(guestId);
        if (existingQueue && existingQueue.length >= MAX_QUEUED_DIALOGS) {
          try {
            callback(false, "");
          } catch {
            // Ignore callback errors on closing guests.
          }
          return;
        }
      }
      nextDialogSeq += 1;
      const record: JavaScriptDialogRecord = {
        seq: nextDialogSeq,
        type,
        message,
        defaultPromptText,
        origin,
        ...(location.url !== undefined ? { url: location.url } : {}),
        autoAccepted: autoAccept,
        timestamp: now(),
      };
      recordHistory(guestId, record);
      if (autoAccept) {
        keepRecent(recentAlerts, guestId, record);
        try {
          deps?.onDialogEvent?.(guestId, record);
        } catch {
          // Observer errors must never re-introduce blocking dialog behavior.
        }
        try {
          callback(true, "");
        } catch {
          // Ignore callback errors on closing guests.
        }
        return;
      }
      let presented = false;
      const entry: OpenDialog = {
        guest,
        dialog: record,
        callback,
        settled: false,
        present: () => {
          const livePresenter = presentPersonDialog();
          if ((entry.forPerson !== true && isAgentOrBackground()) || !livePresenter || presented) return;
          presented = true;
          livePresenter({
            webContentsId: guestId,
            ...(activeOptions?.tabId !== undefined ? { tabId: activeOptions.tabId } : {}),
            dialog: record,
            answer: (reply) => {
              if (entry.settled || openDialogs.get(guestId) !== entry) return false;
              return settleOpen(guestId, reply.accept, reply.promptText ?? "");
            },
          });
        },
      };
      // Concurrent subframe dialogs queue in bounded FIFO order; beyond cap fail closed by dismissing.
      if (openDialogs.has(guestId)) {
        let queue = queuedDialogs.get(guestId);
        if (!queue) {
          queue = [];
          queuedDialogs.set(guestId, queue);
        }
        queue.push(entry);
        return;
      }
      activateOpenDialog(guestId, entry);
    };

    const onRunDialog = (...args: unknown[]): void => {
      const parsed = extractRunDialogArgs(args);
      if (!parsed) return;
      runDialog(parsed.info, parsed.callback);
    };

    const onSyncPrompt = (event: Electron.IpcMainEvent, rawPayload: unknown): void => {
      const payload =
        typeof rawPayload === "object" && rawPayload !== null
          ? (rawPayload as Record<string, unknown>)
          : {};
      const message =
        typeof payload["message"] === "string"
          ? payload["message"].slice(0, MAX_SYNC_PROMPT_CHARS)
          : "";
      const defaultPromptText =
        typeof payload["defaultPromptText"] === "string"
          ? payload["defaultPromptText"].slice(0, MAX_SYNC_PROMPT_CHARS)
          : "";
      const senderFrame = (event as { readonly senderFrame?: { readonly origin?: unknown; readonly url?: unknown } | null })?.senderFrame;
      const senderOrigin =
        typeof senderFrame?.origin === "string" && senderFrame.origin.length > 0 ? senderFrame.origin : undefined;
      const senderUrl =
        typeof senderFrame?.url === "string" && senderFrame.url.length > 0 ? senderFrame.url : undefined;
      const frame =
        senderOrigin !== undefined || senderUrl !== undefined
          ? {
              ...(senderOrigin !== undefined ? { origin: senderOrigin } : {}),
              ...(senderUrl !== undefined ? { url: senderUrl } : {}),
            }
          : undefined;
      let replied = false;
      const reply: RunDialogCallback = (accepted, userInput) => {
        if (replied) return;
        replied = true;
        try {
          event.returnValue = accepted ? userInput : null;
        } catch {
          // Ignore returnValue assignment errors if the guest already tore down.
        }
      };
      runDialog(
        {
          dialogType: "prompt",
          messageText: message,
          defaultPromptText,
          ...(frame !== undefined ? { frame } : {}),
        },
        reply,
      );
    };

    const cancelActiveDialog = (): void => {
      drainQueuedDialogs(guestId, false);
      if (!settleOpen(guestId, false, "", false)) return;
      try {
        deps?.onDialogsCancelled?.(guestId);
      } catch {
        // Observer errors must never break dialog cancellation cleanup.
      }
    };

    const onCancelDialogs = (): void => {
      cancelActiveDialog();
    };

    const onWillPreventUnload = (event: Electron.Event): void => {
      // BR-DIALOG-01: a tab the agent drives never blocks on beforeunload.
      if ((activeOptions?.isAgentDriven ?? isAgentOrBackground)()) {
        if (typeof event?.preventDefault === "function") event.preventDefault();
        // The page's unsaved work was left without asking anyone: keep an entry of it.
        nextDialogSeq += 1;
        const origin = currentOrigin();
        const record: JavaScriptDialogRecord = {
          seq: nextDialogSeq, type: "beforeunload", message: "", defaultPromptText: "", origin, autoAccepted: true, timestamp: now(),
        };
        recordHistory(guestId, record);
        try {
          deps?.onDialogEvent?.(guestId, record);
        } catch {
          // Observer errors must never re-introduce blocking dialog behavior.
        }
        return;
      }
      // #5783: Electron shows nothing itself and wants the answer before this returns, so a person-owned tab asks
      // now; Cancel, a prompt that fails and a tab with no prompt keep the page and its unsaved work.
      const ask = activeOptions?.onBeforeUnload ?? deps?.onBeforeUnload;
      if (!ask) return;
      let leave = false;
      try {
        leave =
          ask({
            webContentsId: guestId,
            ...(activeOptions?.tabId !== undefined ? { tabId: activeOptions.tabId } : {}),
            origin: currentOrigin(),
          }) === true;
      } catch {
        leave = false;
      }
      if (leave && typeof event?.preventDefault === "function") event.preventDefault();
    };

    const onDidStartNavigation = (
      event: Electron.Event<Electron.WebContentsDidStartNavigationEventParams>,
    ): void => {
      if (event?.isMainFrame && !event.isSameDocument) {
        recentAlerts.delete(guestId);
        notices.delete(guestId);
        cancelActiveDialog();
      }
    };

    let disposed = false;
    const dispose = (options?: { readonly closing?: boolean }): void => {
      if (disposed) return;
      disposed = true;
      drainQueuedDialogs(guestId, options?.closing === true);
      const open = openDialogs.get(guestId);
      if (open && open.guest === guest) {
        // Auto-accept beforeunload on tab close; dismiss confirm/prompt so renderer teardown never hangs.
        const acceptOnClose = options?.closing === true && open.dialog.type === "beforeunload";
        settleOpen(guestId, acceptOnClose, "", false);
      }
      if (installed.get(guestId)?.guest === guest) {
        installed.delete(guestId);
      }
      recentAlerts.delete(guestId);
      notices.delete(guestId);
      dialogHistory.delete(guestId);
      openWaiters.delete(guestId);
      notifyCloseWaiters(guestId);
      try {
        events.off?.("-run-dialog", onRunDialog);
        events.off?.("-cancel-dialogs", onCancelDialogs);
        if (typeof guestIpc?.off === "function") {
          guestIpc.off(PREVIEW_SYNC_PROMPT_CHANNEL, onSyncPrompt as never);
        } else {
          guestIpc?.removeListener?.(PREVIEW_SYNC_PROMPT_CHANNEL, onSyncPrompt as never);
        }
        guest.off("will-prevent-unload", onWillPreventUnload);
        guest.off("did-start-navigation", onDidStartNavigation);
        guest.off("destroyed", onDestroyed);
      } catch {
        // Ignore listener removal errors on an already destroyed WebContents (DF-502).
      }
    };

    const onDestroyed = (): void => {
      dispose({ closing: true });
    };

    events.on?.("-run-dialog", onRunDialog);
    events.on?.("-cancel-dialogs", onCancelDialogs);
    guestIpc?.on?.(PREVIEW_SYNC_PROMPT_CHANNEL, onSyncPrompt as never);
    guest.on("will-prevent-unload", onWillPreventUnload);
    guest.on("did-start-navigation", onDidStartNavigation);
    guest.once("destroyed", onDestroyed);

    installed.set(guestId, {
      guest,
      dispose,
      updateOptions: (next) => {
        if (!next) return;
        activeOptions = {
          ...(activeOptions?.tabId !== undefined ? { tabId: activeOptions.tabId } : {}),
          ...(activeOptions?.isAgentOrBackground !== undefined ? { isAgentOrBackground: activeOptions.isAgentOrBackground } : {}),
          ...(activeOptions?.isAgentDriven !== undefined ? { isAgentDriven: activeOptions.isAgentDriven } : {}),
          ...(activeOptions?.onPersonDialog !== undefined ? { onPersonDialog: activeOptions.onPersonDialog } : {}),
          ...(activeOptions?.onBeforeUnload !== undefined ? { onBeforeUnload: activeOptions.onBeforeUnload } : {}),
          ...next,
        };
      },
    });
    return dispose;
  };

  return {
    install,
    answer(webContentsId: number, answer: JavaScriptDialogAnswer): boolean {
      return settleOpen(webContentsId, answer.accept, answer.promptText ?? "");
    },
    /** Shows the person the dialogs this page still waits on; the agent they were held for is gone. */
    giveToPerson(webContentsId: number): void {
      const open = openDialogs.get(webContentsId);
      for (const entry of [...(open ? [open] : []), ...(queuedDialogs.get(webContentsId) ?? [])]) entry.forPerson = true;
      try {
        open?.present?.();
      } catch {
        // The dialog stays open and can still be answered by the page's own close.
      }
    },
    hasOpen(webContentsId: number): boolean {
      return openDialogs.has(webContentsId);
    },
    waitForOpen(webContentsId: number): { readonly promise: Promise<JavaScriptDialogRecord>; readonly cancel: () => void } {
      const existing = openDialogs.get(webContentsId);
      if (existing && !existing.settled) {
        return { promise: Promise.resolve(existing.dialog), cancel: () => undefined };
      }
      let settled = false;
      let resolveFn!: (record: JavaScriptDialogRecord) => void;
      const promise = new Promise<JavaScriptDialogRecord>((resolve) => {
        resolveFn = resolve;
      });
      const listener = (record: JavaScriptDialogRecord) => {
        if (settled) return;
        settled = true;
        resolveFn(record);
      };
      let set = openWaiters.get(webContentsId);
      if (!set) {
        set = new Set();
        openWaiters.set(webContentsId, set);
      }
      set.add(listener);
      return {
        promise,
        cancel: () => {
          settled = true;
          const current = openWaiters.get(webContentsId);
          if (!current) return;
          current.delete(listener);
          if (current.size === 0) openWaiters.delete(webContentsId);
        },
      };
    },
    /**
     * Resolves once no dialog holds the guest's page. window.prompt() is a synchronous IPC message here, so Chromium
     * sends no Page.javascriptDialogClosed for it: this is the only signal that its answer went out.
     */
    waitForClose(webContentsId: number): { readonly promise: Promise<void>; readonly cancel: () => void } {
      if (!openDialogs.has(webContentsId)) return { promise: Promise.resolve(), cancel: () => undefined };
      let resolveFn!: () => void;
      const promise = new Promise<void>((resolve) => { resolveFn = resolve; });
      const waiters = closeWaiters.get(webContentsId) ?? new Set<() => void>();
      closeWaiters.set(webContentsId, waiters);
      waiters.add(resolveFn);
      return {
        promise,
        cancel: () => {
          waiters.delete(resolveFn);
          if (waiters.size === 0 && closeWaiters.get(webContentsId) === waiters) closeWaiters.delete(webContentsId);
        },
      };
    },
    /**
     * Shows the agent something the browser refused on its page (a popup over the limit), in recentAlerts beside the
     * page's own alerts, which a navigation clears.
     */
    recordNotice(webContentsId: number, message: string): void {
      if (!installed.has(webContentsId)) return;
      nextDialogSeq += 1;
      keepRecent(notices, webContentsId, { seq: nextDialogSeq, type: "alert", message, defaultPromptText: "", origin: "", autoAccepted: true, timestamp: now() });
    },
    getState(webContentsId: number): TabDialogState {
      const alerts = recentAlerts.get(webContentsId);
      return {
        open: openDialogs.get(webContentsId)?.dialog ?? null,
        recentAlert: alerts && alerts.length > 0 ? (alerts[alerts.length - 1] ?? null) : null,
        history: [...(dialogHistory.get(webContentsId) ?? [])],
      };
    },
    recentAlerts(webContentsId: number): ReadonlyArray<JavaScriptDialogRecord> {
      return [...(recentAlerts.get(webContentsId) ?? []), ...(notices.get(webContentsId) ?? [])]
        .sort((a, b) => a.seq - b.seq)
        .slice(-MAX_RECENT_ALERTS);
    },
    observedDialog(webContentsId: number): ObservedJavaScriptDialog | null {
      const format = (record: JavaScriptDialogRecord): ObservedJavaScriptDialog => ({
        seq: record.seq,
        type: record.type,
        message: record.message,
        ...(record.origin.length > 0 ? { origin: record.origin } : {}),
        ...(record.url !== undefined ? { url: record.url } : {}),
      });
      const open = openDialogs.get(webContentsId);
      if (open) return format(open.dialog);
      const alerts = recentAlerts.get(webContentsId);
      const alert = alerts && alerts.length > 0 ? alerts[alerts.length - 1] : undefined;
      return alert ? format(alert) : null;
    },
    disposeFor(webContentsId: number, options?: { readonly closing?: boolean }): void {
      installed.get(webContentsId)?.dispose(options);
    },
  };
}
