// Human input, menu-shortcut routing, and forwarded keybindings for embedded browser preview guests:
// - Keeps track of recent human input to set tab ownership to "human" for HUMAN_INPUT_IDLE_MS.
// - Intercepts mouse back/forward thumb buttons so navigation stays inside the preview guest.
// - Routes editing shortcuts, forwarded workspace shortcuts, and refresh chords without disrupting
//   native CJK/IME composition or dead-key input.
// - Forwards guest recording pointer events to Recording.ts when recording is active.
import { matchesKeybindingShortcut } from "./keybindings.ts";
import {
  HUMAN_INPUT_CHANNEL,
  PAGE_UNHANDLED_SHORTCUT_CHANNEL,
  RECORDING_INPUT_CHANNEL,
  THUMB_PRESS_CHANNEL,
} from "./GuestProtocol.ts";
import { attempt } from "./ManagerErrors.ts";
import type { PreviewForwardedShortcut } from "./previewContracts.ts";
import { isPreviewEditingShortcut } from "./previewEditingShortcut.ts";
import type { PreviewPort } from "./previewPort.ts";
import { isPreviewRefreshShortcut } from "./previewRefresh.ts";
import type { TabStore } from "./TabLife.ts";
import { forwardPreviewCommand } from "./workspaceFocus.ts";

/** How long a person's click or key keeps the tab controller marked "human". */
export const HUMAN_INPUT_IDLE_MS = 750;

const pageFirstShortcuts: ReadonlySet<string> = new Set([
  "preview.find",
  "preview.zoomIn",
  "preview.zoomOut",
  "preview.resetZoom",
]);

interface PageShortcut {
  readonly key: string;
  readonly code: string;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
}

/**
 * Returns true when an Electron keyboard input event belongs to an active IME
 * composition or dead-key sequence. Skipping menu-shortcut toggles and chord
 * interception during these events preserves native CJK syllable composition.
 */
export const isImeComposingInput = (input: Electron.Input): boolean =>
  input.isComposing === true ||
  input.key === "Process" ||
  input.key === "Dead" ||
  (input as { readonly keyCode?: number }).keyCode === 229;

const isComposingHumanKeyPayload = (raw: unknown): boolean => {
  if (typeof raw !== "object" || raw === null) return false;
  const value = raw as Record<string, unknown>;
  return (
    value["kind"] === "key" &&
    (value["isComposing"] === true ||
      value["key"] === "Process" ||
      value["key"] === "Dead" ||
      value["keyCode"] === 229)
  );
};

const decodePageShortcut = (input: unknown): PageShortcut | undefined => {
  if (typeof input !== "object" || input === null) return undefined;
  const value = input as Record<string, unknown>;
  if (
    typeof value["key"] !== "string" ||
    typeof value["code"] !== "string" ||
    typeof value["ctrlKey"] !== "boolean" ||
    typeof value["metaKey"] !== "boolean" ||
    typeof value["altKey"] !== "boolean" ||
    typeof value["shiftKey"] !== "boolean"
  ) {
    return undefined;
  }
  if (
    value["isComposing"] === true ||
    value["keyCode"] === 229 ||
    value["key"] === "Process" ||
    value["key"] === "Dead"
  ) {
    return undefined;
  }
  return {
    key: value["key"],
    code: value["code"],
    ctrlKey: value["ctrlKey"],
    metaKey: value["metaKey"],
    altKey: value["altKey"],
    shiftKey: value["shiftKey"],
  };
};

/** A paired-person remote live-view input dispatched via CDP that will echo back on HUMAN_INPUT_CHANNEL. */
export type RemoteInputEcho =
  | { readonly kind: "pointer"; readonly x: number; readonly y: number; readonly button: number }
  | { readonly kind: "key"; readonly key: string; readonly code: string };

const REMOTE_ECHO_TTL_MS = 250;
const REMOTE_ECHO_INFLIGHT_MAX_MS = 5_000;
const MAX_REMOTE_ECHO_ENTRIES = 16;

export type GuestInput = ReturnType<typeof createGuestInput>;

export const createGuestInput = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  /** Optional recording input forwarder bound by Manager.ts. */
  readonly onRecordingInput?: (tabId: string, wc: Electron.WebContents, input: unknown) => void;
}) => {
  const { port, store } = deps;
  const hostPlatform = port.platform;
  let forwardedShortcuts: ReadonlyArray<PreviewForwardedShortcut> = [];
  // Cache the last applied menu-shortcut flag per WebContents so redundant native calls are avoided.
  const ignoreMenuShortcutsByContents = new WeakMap<Electron.WebContents, boolean>();
  // Bounded per-tab queue of recently dispatched remote live-view CDP inputs so their async
  // guestPreload HUMAN_INPUT_CHANNEL echoes are absorbed without misclassifying them as local desktop takeovers.
  const remoteEchoesByTab = new Map<string, Array<{ readonly echo: RemoteInputEcho; expiresAt: number }>>();
  const noteRemoteInput = (tabId: string, echo: RemoteInputEcho): ((succeeded: boolean) => void) => {
    const now = port.now();
    let entries = remoteEchoesByTab.get(tabId);
    if (!entries) {
      entries = [];
      remoteEchoesByTab.set(tabId, entries);
    }
    while (entries.length > 0 && (entries[0]?.expiresAt ?? 0) <= now) entries.shift();
    const entry = { echo, expiresAt: now + REMOTE_ECHO_INFLIGHT_MAX_MS };
    entries.push(entry);
    if (entries.length > MAX_REMOTE_ECHO_ENTRIES) entries.shift();
    return (succeeded: boolean) => {
      const current = remoteEchoesByTab.get(tabId);
      if (!current) return;
      const idx = current.indexOf(entry);
      if (idx === -1) return;
      if (succeeded) {
        entry.expiresAt = port.now() + REMOTE_ECHO_TTL_MS;
      } else {
        current.splice(idx, 1);
        if (current.length === 0) remoteEchoesByTab.delete(tabId);
      }
    };
  };
  const consumeRemoteEcho = (tabId: string, wc: Electron.WebContents, raw: unknown): boolean => {
    const entries = remoteEchoesByTab.get(tabId);
    if (!entries || entries.length === 0) return false;
    const now = port.now();
    while (entries.length > 0 && (entries[0]?.expiresAt ?? 0) <= now) entries.shift();
    if (entries.length === 0) {
      remoteEchoesByTab.delete(tabId);
      return false;
    }
    if (typeof raw !== "object" || raw === null) return false;
    const value = raw as Record<string, unknown>;
    if (
      value["kind"] === "pointer" &&
      typeof value["x"] === "number" &&
      typeof value["y"] === "number" &&
      typeof value["button"] === "number"
    ) {
      const zoom = !wc.isDestroyed() ? wc.getZoomFactor() || 1 : 1;
      const gx = value["x"];
      const gy = value["y"];
      const gbtn = value["button"];
      const idx = entries.findIndex(({ echo }) => {
        if (echo.kind !== "pointer" || echo.button !== gbtn) return false;
        return (
          (Math.abs(echo.x - gx) <= 4 && Math.abs(echo.y - gy) <= 4) ||
          (zoom !== 1 && Math.abs(echo.x / zoom - gx) <= 4 && Math.abs(echo.y / zoom - gy) <= 4)
        );
      });
      if (idx === -1) return false;
      entries.splice(idx, 1);
      if (entries.length === 0) remoteEchoesByTab.delete(tabId);
      return true;
    }
    if (value["kind"] === "key" && typeof value["key"] === "string" && typeof value["code"] === "string") {
      const gkey = value["key"].toLowerCase();
      const gcode = value["code"];
      const idx = entries.findIndex(({ echo }) => {
        if (echo.kind !== "key") return false;
        return (
          (echo.code !== "" && gcode !== "" && echo.code === gcode) ||
          (echo.key !== "" && echo.key.toLowerCase() === gkey)
        );
      });
      if (idx === -1) return false;
      entries.splice(idx, 1);
      if (entries.length === 0) remoteEchoesByTab.delete(tabId);
      return true;
    }
    return false;
  };

  // Every guest of a focused window reports focus; GuestInput handles guests without a focused frame.
  const holdsKeyboardFocus = (contents: Electron.WebContents) =>
    contents.isFocused() && contents.focusedFrame !== null;
  const applyIgnoreMenuShortcuts = (contents: Electron.WebContents, ignore: boolean): void => {
    if (ignoreMenuShortcutsByContents.get(contents) === ignore) return;
    ignoreMenuShortcutsByContents.set(contents, ignore);
    contents.setIgnoreMenuShortcuts(ignore);
  };
  const syncMenuShortcuts = (contents: Electron.WebContents, input: Electron.Input): void => {
    if (input.type !== "keyDown" || isImeComposingInput(input)) return;
    applyIgnoreMenuShortcuts(
      contents,
      !isPreviewEditingShortcut(input, hostPlatform) || !holdsKeyboardFocus(contents),
    );
  };
  const findForwardedShortcut = (keys: Parameters<typeof matchesKeybindingShortcut>[0]) =>
    !(
      hostPlatform !== "darwin" &&
      keys.ctrlKey &&
      keys.altKey &&
      /^(?:[^a-zA-Z0-9]|Dead)$/u.test(keys.key)
    ) &&
    forwardedShortcuts.find(({ shortcut }) =>
      matchesKeybindingShortcut(keys, shortcut, hostPlatform === "darwin" ? "MacIntel" : hostPlatform),
    );

  /** Installs the guest's input listeners for one attachment; the returned function removes them. */
  const attach = (tabId: string, wc: Electron.WebContents): (() => void) => {
    let humanInputTimer: unknown;
    let humanInputDeadline = 0;
    let listening = true;
    applyIgnoreMenuShortcuts(wc, true);
    const publishHumanController = (controller: "human" | "none"): void => {
      const now = port.now();
      const current = store.get().get(tabId);
      if (
        !current ||
        current.webContentsId !== wc.id ||
        (controller === "human"
          ? !listening || port.fromId(wc.id) !== wc
          : current.controller !== "human" || humanInputDeadline > now)
      )
        return;
      if (current.controller === controller) return;
      const state = { ...current, controller, updatedAt: store.nowIso() };
      store.set(tabId, state);
      store.emitIfCurrent(tabId, state);
    };
    const waitForIdle = (delayMs: number) => {
      humanInputTimer = port.setTimeout(() => {
        const remaining = humanInputDeadline - port.now();
        if (remaining > 0) {
          waitForIdle(remaining);
          return;
        }
        humanInputTimer = undefined;
        publishHumanController("none");
      }, delayMs);
    };
    const handleHumanInput = (): void => {
      if (!listening) return;
      humanInputDeadline = port.now() + HUMAN_INPUT_IDLE_MS;
      if (humanInputTimer === undefined) waitForIdle(HUMAN_INPUT_IDLE_MS);
      publishHumanController("human");
    };
    const humanInput = (_event: unknown, raw?: unknown): void => {
      if (isComposingHumanKeyPayload(raw)) return;
      if (consumeRemoteEcho(tabId, wc, raw)) return;
      handleHumanInput();
    };
    const onBlur = (): void => {
      if (!wc.isDestroyed()) applyIgnoreMenuShortcuts(wc, true);
    };
    // Chromium navigates the outermost WebContents (the host app) on thumb buttons, even from guest iframes.
    const beforeMouse = (event: Electron.Event, mouse: Electron.MouseInputEvent): void => {
      // Electron reports thumb buttons as "back" and "forward", which its typings omit.
      const button: string | undefined = mouse.button;
      if (button !== "back" && button !== "forward") return;
      if (mouse.type !== "mouseDown" && mouse.type !== "mouseUp") return;
      event.preventDefault();
      // The page never sees the press, so the guest replays it; these coordinates are DIPs, not CSS px.
      const zoom = wc.getZoomFactor();
      const phase = mouse.type === "mouseDown" ? "down" : "up";
      wc.send(THUMB_PRESS_CHANNEL, phase, mouse.x / zoom, mouse.y / zoom, button === "back" ? 3 : 4);
      if (phase !== "up") return;
      try {
        attempt({ operation: "mouseNavigate", tabId, webContentsId: wc.id }, () => {
          if (button === "back") {
            if (wc.navigationHistory.canGoBack()) wc.navigationHistory.goBack();
          } else if (wc.navigationHistory.canGoForward()) {
            wc.navigationHistory.goForward();
          }
        });
      } catch {
        // Ignore transient navigation failures on closing guests.
      }
    };
    const beforeInput = (event: Electron.Event, input: Electron.Input): void => {
      if (isImeComposingInput(input)) return;
      syncMenuShortcuts(wc, input);
      const host = wc.hostWebContents;
      const forwarded =
        input.type === "keyDown" &&
        host &&
        !host.isDestroyed() &&
        holdsKeyboardFocus(wc) &&
        findForwardedShortcut({
          key: input.key,
          code: input.code,
          metaKey: input.meta,
          ctrlKey: input.control,
          shiftKey: input.shift,
          altKey: input.alt,
        });
      if (forwarded && host) {
        if (pageFirstShortcuts.has(forwarded.command)) return;
        event.preventDefault();
        if (!input.isAutoRepeat) forwardPreviewCommand(host, forwarded.command);
        return;
      }
      if (isPreviewRefreshShortcut(input, hostPlatform)) {
        event.preventDefault();
        try {
          attempt({ operation: "shortcut.refresh", tabId, webContentsId: wc.id }, () => wc.reload());
        } catch {
          // Ignore transient reload errors on closing guests.
        }
        return;
      }
    };
    const unhandledShortcut = (event: Electron.IpcMainEvent, input: unknown) => {
      const host = wc.hostWebContents;
      if (event.senderFrame !== wc.mainFrame || !host || host.isDestroyed() || !holdsKeyboardFocus(wc))
        return;
      const keys = decodePageShortcut(input);
      if (keys === undefined) return;
      const forwarded = findForwardedShortcut(keys);
      if (forwarded && pageFirstShortcuts.has(forwarded.command))
        forwardPreviewCommand(host, forwarded.command);
    };
    const recordingInput = (_event: unknown, raw: unknown): void => {
      deps.onRecordingInput?.(tabId, wc, raw);
    };
    wc.ipc.on(PAGE_UNHANDLED_SHORTCUT_CHANNEL, unhandledShortcut);
    wc.ipc.on(HUMAN_INPUT_CHANNEL, humanInput);
    wc.ipc.on(RECORDING_INPUT_CHANNEL, recordingInput);
    wc.on("before-input-event", beforeInput);
    wc.on("before-mouse-event", beforeMouse);
    wc.on("blur", onBlur);
    return () => {
      // Remove listeners first, then clear the cached shortcut flag and human controller timer.
      if (humanInputTimer !== undefined) port.clearTimeout(humanInputTimer);
      humanInputTimer = undefined;
      ignoreMenuShortcutsByContents.delete(wc);
      remoteEchoesByTab.delete(tabId);
      try {
        wc.ipc.off(PAGE_UNHANDLED_SHORTCUT_CHANNEL, unhandledShortcut);
        wc.off("before-input-event", beforeInput);
        wc.off("before-mouse-event", beforeMouse);
        wc.off("blur", onBlur);
        wc.ipc.off(HUMAN_INPUT_CHANNEL, humanInput);
        wc.ipc.off(RECORDING_INPUT_CHANNEL, recordingInput);
      } catch {
        // Ignore errors when detaching listeners from an already destroyed WebContents.
      }
      listening = false;
      humanInputDeadline = 0;
      publishHumanController("none");
    };
  };

  return {
    attach,
    noteRemoteInput,
    syncMenuShortcuts,
    setForwardedShortcuts: (shortcuts: ReadonlyArray<PreviewForwardedShortcut>): void => {
      forwardedShortcuts = shortcuts;
    },
  };
};
