// Human input on a preview guest: GOAT v1 apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2, adapted to plain
// TypeScript (no Effect; lane P3-B plan D1/D2):
// - pageFirstShortcuts + decodePageShortcut :150-165,
// - human input -> controller "human" for 750 ms, then "none" (:1180-1268; owner decision "click = v1 0.75 s
//   signal", PRD browser.md), without the recording-controller send (:1213-1218, recording is slice 2),
// - mouse back/forward thumb buttons :1272-1298, editing/menu shortcuts :1300-1307, forwarded shortcuts and the
//   refresh chord :1308-1354, page-unhandled shortcuts :1355-1369, setForwardedShortcuts :3342-3345.
// - slice 2b: the guest's recording input listener :1250-1267 (wc.ipc RECORDING_INPUT_CHANNEL; Recording.ts checks
//   and forwards it). v1's RECORDING_CONTROLLER sends (:1213-1218) are not lifted: they fed the in-page recording
//   cursor, which GOAT 2 does not draw (plan 2b Revision A1).
// v1's Effect fiber that slept until the human deadline is a timer here: same deadline arithmetic.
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

/** How long a person's click or key keeps the tab "human" (v1 Manager.ts:1252). */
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

// v1 decodePageShortcut (Schema.decodeUnknownOption of the same struct).
const decodePageShortcut = (input: unknown): PageShortcut | undefined => {
  if (typeof input !== "object" || input === null) return undefined;
  const value = input as Record<string, unknown>;
  return typeof value["key"] === "string" &&
    typeof value["code"] === "string" &&
    typeof value["ctrlKey"] === "boolean" &&
    typeof value["metaKey"] === "boolean" &&
    typeof value["altKey"] === "boolean" &&
    typeof value["shiftKey"] === "boolean"
    ? {
        key: value["key"],
        code: value["code"],
        ctrlKey: value["ctrlKey"],
        metaKey: value["metaKey"],
        altKey: value["altKey"],
        shiftKey: value["shiftKey"],
      }
    : undefined;
};

export type GuestInput = ReturnType<typeof createGuestInput>;

export const createGuestInput = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  /** Recording.ts handleGuestInput (bound late by Manager.ts). */
  readonly onRecordingInput?: (tabId: string, wc: Electron.WebContents, input: unknown) => void;
}) => {
  const { port, store } = deps;
  const hostPlatform = port.platform;
  let forwardedShortcuts: ReadonlyArray<PreviewForwardedShortcut> = [];

  // Every guest of a focused window reports focus; GuestInput handles guests without a focused frame.
  const holdsKeyboardFocus = (contents: Electron.WebContents) =>
    contents.isFocused() && contents.focusedFrame !== null;
  const syncMenuShortcuts = (contents: Electron.WebContents, input: Electron.Input): void => {
    if (input.type !== "keyDown") return;
    contents.setIgnoreMenuShortcuts(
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
    // v1 also handed a pointer signal's point (isPreviewInputSignal) to the recording cursor; recording is
    // slice 2, so the signal's content is not read yet.
    const handleHumanInput = (): void => {
      if (!listening) return;
      humanInputDeadline = port.now() + HUMAN_INPUT_IDLE_MS;
      if (humanInputTimer === undefined) waitForIdle(HUMAN_INPUT_IDLE_MS);
      publishHumanController("human");
    };
    const humanInput = (): void => {
      handleHumanInput();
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
        // v1: Effect.ignore.
      }
    };
    const beforeInput = (event: Electron.Event, input: Electron.Input): void => {
      syncMenuShortcuts(wc, input);
      const host = wc.hostWebContents;
      const forwarded =
        input.type === "keyDown" &&
        !input.isComposing &&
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
          // v1: Effect.ignore.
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
    return () => {
      // v1 closed the attachment scope: listeners off first, then the human controller ends.
      if (humanInputTimer !== undefined) port.clearTimeout(humanInputTimer);
      humanInputTimer = undefined;
      try {
        wc.ipc.off(PAGE_UNHANDLED_SHORTCUT_CHANNEL, unhandledShortcut);
        wc.off("before-input-event", beforeInput);
        wc.off("before-mouse-event", beforeMouse);
        wc.ipc.off(HUMAN_INPUT_CHANNEL, humanInput);
        wc.ipc.off(RECORDING_INPUT_CHANNEL, recordingInput);
      } catch {
        // v1: attempt({ operation: "detachListeners" }).pipe(Effect.ignore).
      }
      listening = false;
      humanInputDeadline = 0;
      publishHumanController("none");
    };
  };

  return {
    attach,
    syncMenuShortcuts,
    setForwardedShortcuts: (shortcuts: ReadonlyArray<PreviewForwardedShortcut>): void => {
      forwardedShortcuts = shortcuts;
    },
  };
};
