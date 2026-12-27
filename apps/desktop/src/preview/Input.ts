// Human input, menu-shortcut routing, and forwarded keybindings for embedded browser preview guests:
// - Keeps track of recent human input to set tab ownership to "human" for HUMAN_INPUT_IDLE_MS.
// - Intercepts mouse back/forward thumb buttons so navigation stays inside the preview guest.
// - Routes editing shortcuts, forwarded workspace shortcuts, and the refresh and hard reload chords without
//   disrupting native CJK/IME composition or dead-key input.
// - Forwards guest recording pointer events to Recording.ts when recording is active.
import type { AgentKeyboardShield } from "./AgentKeyboardShield.ts";
import { createBackgroundPointerGuard } from "./backgroundPointerGuard.ts";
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
import { isPreviewHardReloadShortcut } from "./previewHardReload.ts";
import { isPreviewRefreshShortcut } from "./previewRefresh.ts";
import type { TabStore } from "./TabLife.ts";
import { forwardPreviewCommand } from "./workspaceFocus.ts";

/** How long a person's simple incidental click keeps the tab controller marked "human". */
export const HUMAN_INPUT_IDLE_MS = 750;

/** How long a person's keyboard typing or IME composition keeps the tab controller marked "human" (BR-COOP-01). */
export const HUMAN_TYPING_IDLE_MS = 3_000;

/**
 * Post-release grace window (ms) that absorbs any guestPreload HUMAN_INPUT_CHANNEL report of the injected input's
 * kind, for agent input that has no single expected echo (key up, insertText, pointer moves). It swallows unmatched
 * human input too, so it stays short; injected inputs with an expected echo rely on AGENT_INPUT_ECHO_TTL_MS instead.
 */
export const AGENT_INPUT_RELEASE_GRACE_MS = 150;

/**
 * How long (ms) after an agent input injection settles its expected guest echo (the injected keydown or pointerdown)
 * stays pending. Each pending echo is consumed by the first matching report, so a human key or click that matches no
 * pending echo still counts as human. The guest's report reaches the main process asynchronously and can be handled
 * well after the injection settled (for example while the main process is busy capturing the page), so this outlasts
 * AGENT_INPUT_RELEASE_GRACE_MS.
 */
export const AGENT_INPUT_ECHO_TTL_MS = 1_000;

/** Broad input kind carried by an agent input injection window. */
export type AgentInputKind = "pointer" | "key" | "wheel" | "any";

export interface AgentInputInjectionOptions {
  readonly wc?: Electron.WebContents;
  readonly echo?: RemoteInputEcho;
  readonly kind?: AgentInputKind;
  /** The input presses the page without an echo to match; a press may take the window's focus. */
  readonly presses?: boolean;
}

const mouseButtonToDomButton = (button: unknown): number => {
  if (button === "middle") return 1;
  if (button === "right") return 2;
  if (button === "back") return 3;
  if (button === "forward") return 4;
  return 0;
};

/** Derives agent-input suppression options and expected echo for an effecting CDP input call, or null if non-input. */
export const agentInputOptionsForCdp = (
  method: string,
  params: Record<string, unknown>,
): AgentInputInjectionOptions | null => {
  if (method === "Input.dispatchMouseEvent") {
    const type = params["type"];
    const x = params["x"];
    const y = params["y"];
    if (type === "mousePressed" && typeof x === "number" && typeof y === "number") {
      return {
        kind: "pointer",
        echo: { kind: "pointer", x, y, button: mouseButtonToDomButton(params["button"]) },
      };
    }
    if (type === "mouseWheel") {
      if (typeof x === "number" && typeof y === "number") {
        return { kind: "wheel", echo: { kind: "wheel", x, y } };
      }
      return { kind: "wheel" };
    }
    return { kind: "pointer" };
  }
  if (method === "Input.dispatchKeyEvent") {
    const type = params["type"];
    const key = typeof params["key"] === "string" ? params["key"] : "";
    const code = typeof params["code"] === "string" ? params["code"] : "";
    if ((type === "keyDown" || type === "rawKeyDown") && (key !== "" || code !== "")) {
      return { kind: "key", echo: { kind: "key", key, code } };
    }
    return { kind: "key" };
  }
  if (method === "Input.insertText" || method === "Input.imeSetComposition") return { kind: "key" };
  if (method === "Input.dispatchTouchEvent") return { kind: "pointer", presses: params["type"] === "touchStart" };
  if (method === "Input.dispatchDragEvent") return { kind: "pointer" };
  return null;
};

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
  | { readonly kind: "key"; readonly key: string; readonly code: string }
  | { readonly kind: "wheel"; readonly x: number; readonly y: number };

const REMOTE_ECHO_TTL_MS = 250;
const REMOTE_ECHO_INFLIGHT_MAX_MS = 5_000;
/** Clock slack between the guest's wall time stamp and main's when an echo entry or grace window started. */
const SEEN_AT_SLACK_MS = 50;
const MAX_REMOTE_ECHO_ENTRIES = 16;
// Agent typing can inject many keys while their echoes are still pending; dropping a pending entry would let its echo
// count as human input.
const MAX_AGENT_ECHO_ENTRIES = 128;

const mergeAgentInputKind = (prev: AgentInputKind | undefined, next: AgentInputKind): AgentInputKind => {
  if (prev === undefined || prev === next) return next;
  return "any";
};

const matchesInputEcho = (wc: Electron.WebContents | undefined, echo: RemoteInputEcho, raw: unknown): boolean => {
  if (typeof raw !== "object" || raw === null) return false;
  const value = raw as Record<string, unknown>;
  if (
    echo.kind === "pointer" &&
    value["kind"] === "pointer" &&
    typeof value["x"] === "number" &&
    typeof value["y"] === "number" &&
    typeof value["button"] === "number"
  ) {
    const zoom = wc && !wc.isDestroyed() ? wc.getZoomFactor() || 1 : 1;
    const gx = value["x"];
    const gy = value["y"];
    const gbtn = value["button"];
    if (echo.button !== gbtn) return false;
    return (
      (Math.abs(echo.x - gx) <= 4 && Math.abs(echo.y - gy) <= 4) ||
      (zoom !== 1 && Math.abs(echo.x / zoom - gx) <= 4 && Math.abs(echo.y / zoom - gy) <= 4)
    );
  }
  if (
    echo.kind === "key" &&
    value["kind"] === "key" &&
    typeof value["key"] === "string" &&
    typeof value["code"] === "string"
  ) {
    const gkey = value["key"].toLowerCase();
    const gcode = value["code"];
    return (
      (echo.code !== "" && gcode !== "" && echo.code === gcode) ||
      (echo.key !== "" && echo.key.toLowerCase() === gkey)
    );
  }
  if (
    echo.kind === "wheel" &&
    value["kind"] === "wheel" &&
    typeof value["x"] === "number" &&
    typeof value["y"] === "number"
  ) {
    const zoom = wc && !wc.isDestroyed() ? wc.getZoomFactor() || 1 : 1;
    const gx = value["x"];
    const gy = value["y"];
    return (
      (Math.abs(echo.x - gx) <= 4 && Math.abs(echo.y - gy) <= 4) ||
      (zoom !== 1 && Math.abs(echo.x / zoom - gx) <= 4 && Math.abs(echo.y / zoom - gy) <= 4)
    );
  }
  return false;
};

export type GuestInput = ReturnType<typeof createGuestInput>;

export const createGuestInput = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  /** Optional recording input forwarder bound by Manager.ts. */
  readonly onRecordingInput?: (tabId: string, wc: Electron.WebContents, input: unknown) => void;
  /** Optional managed popup resolver bound by Manager.ts. */
  readonly resolvePopup?: (tabId: string) => { readonly webContents: Electron.WebContents } | undefined;
  /** Wakes a hidden guest (unthrottled, no longer frozen) before agent input reaches it; bound by Manager.ts. */
  readonly wakeForAgentInput?: (tabId: string, wc: Electron.WebContents) => Promise<void>;
  /** Keeps the person's keyboard out of a tab an agent holds; bound by Manager.ts. */
  readonly keyboardShield?: AgentKeyboardShield;
  /** Wall clock the guest stamps its reports with (Date.now); tests pass a fake. */
  readonly wallNow?: () => number;
}) => {
  const { port, store, keyboardShield } = deps;
  const wallNow = deps.wallNow ?? (() => Date.now());
  const hostPlatform = port.platform;
  let forwardedShortcuts: ReadonlyArray<PreviewForwardedShortcut> = [];
  // Cache the last applied menu-shortcut flag per WebContents so redundant native calls are avoided.
  const ignoreMenuShortcutsByContents = new WeakMap<Electron.WebContents, boolean>();
  // Bounded per-tab queue of recently dispatched remote live-view CDP inputs so their async
  // guestPreload HUMAN_INPUT_CHANNEL echoes are absorbed without misclassifying them as local desktop takeovers.
  const remoteEchoesByTab = new Map<string, Array<{ readonly echo: RemoteInputEcho; expiresAt: number; readonly createdAt?: number }>>();
  // Per-tab agent CDP/widget input injection state (BD-208: nested injection depth counter + post-release grace & echo queue).
  const agentInjectionDepthByTab = new Map<string, number>();
  /** The part of that depth that may press a mouse button. */
  const agentPointerDepthByTab = new Map<string, number>();
  const agentGraceByTab = new Map<string, { expiresAt: number; kind: AgentInputKind; readonly startedAt: number }>();
  const agentEchoesByTab = new Map<string, Array<{ readonly echo: RemoteInputEcho; expiresAt: number; readonly createdAt?: number }>>();
  const incidentalHumanTabs = new Set<string>();
  const typingEpisodeTabs = new Set<string>();
  const explicitHumanTakeoverTabs = new Set<string>();
  const popupHumanTabs = new Set<string>();
  const popupControllerListeners = new Set<(tabId: string, controller: "human" | "none") => void>();
  const emitPopupController = (tabId: string, controller: "human" | "none"): void => {
    for (const fn of [...popupControllerListeners]) {
      try {
        fn(tabId, controller);
      } catch {
        // Ignore subscriber errors on popup controller transitions.
      }
    }
  };
  const tabControlHooks = new Map<
    string,
    {
      readonly publish: (controller: "human" | "none", force?: boolean) => void;
      readonly cancelTimer: () => void;
      readonly isTimerActive: () => boolean;
    }
  >();

  /**
   * When the guest saw the input, on port.now()'s clock (live retro 2026-12-11). The guest stamps each report with its
   * wall time; main can handle the message well after that (busy parsing a page snapshot or capturing), and judging
   * the echo and grace windows by that late handling time turned the agent's own click on a fresh tab into "human".
   */
  const seenAt = (raw: unknown): number => {
    const now = port.now();
    const sentAt = typeof raw === "object" && raw !== null ? (raw as Record<string, unknown>)["sentAt"] : undefined;
    if (typeof sentAt !== "number" || !Number.isFinite(sentAt)) return now;
    return now - Math.min(Math.max(0, wallNow() - sentAt), REMOTE_ECHO_INFLIGHT_MAX_MS);
  };
  const consumeEchoFrom = (
    bucket: Map<string, Array<{ readonly echo: RemoteInputEcho; expiresAt: number; readonly createdAt?: number }>>,
    tabId: string,
    wc: Electron.WebContents,
    raw: unknown,
  ): boolean => {
    const entries = bucket.get(tabId);
    if (!entries || entries.length === 0) return false;
    const at = seenAt(raw);
    // An entry pending when the guest saw the input matches it, even if it expired while main was busy; an entry
    // created after that moment cannot be its echo.
    const idx = entries.findIndex(
      ({ echo, expiresAt, createdAt }) =>
        expiresAt > at && (createdAt === undefined || createdAt <= at + SEEN_AT_SLACK_MS) && matchesInputEcho(wc, echo, raw),
    );
    if (idx !== -1) entries.splice(idx, 1);
    // A report can be stamped up to REMOTE_ECHO_INFLIGHT_MAX_MS before main handles it, so an entry stays matchable
    // that long past its expiry for reports still queued behind this one.
    const watermark = port.now() - REMOTE_ECHO_INFLIGHT_MAX_MS;
    for (let i = entries.length - 1; i >= 0; i -= 1) if ((entries[i]?.expiresAt ?? 0) <= watermark) entries.splice(i, 1);
    if (entries.length === 0) bucket.delete(tabId);
    return idx !== -1;
  };
  const noteRemoteInput = (tabId: string, echo: RemoteInputEcho): ((succeeded: boolean) => void) => {
    const now = port.now();
    let entries = remoteEchoesByTab.get(tabId);
    if (!entries) {
      entries = [];
      remoteEchoesByTab.set(tabId, entries);
    }
    while (entries.length > 0 && (entries[0]?.expiresAt ?? 0) <= now - REMOTE_ECHO_INFLIGHT_MAX_MS) entries.shift();
    const entry = { echo, expiresAt: now + REMOTE_ECHO_INFLIGHT_MAX_MS, createdAt: now };
    entries.push(entry);
    if (entries.length > MAX_REMOTE_ECHO_ENTRIES) entries.shift();
    return (succeeded: boolean) => {
      // Before the lookup: the page may have reported the press already, which used the entry up.
      if (succeeded && echo.kind === "pointer") keyboardShield?.pressLanded(tabId);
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
  const consumeRemoteEcho = (tabId: string, wc: Electron.WebContents, raw: unknown): boolean =>
    consumeEchoFrom(remoteEchoesByTab, tabId, wc, raw);

  // Pointer input of a person on another machine goes out over CDP, outside withAgentInputInjection. Its depth marks it for the
  // background pointer guard without using up the echo that the guest's own report still has to match.
  const remotePointerDepthByTab = new Map<string, number>();
  const withRemotePointerInput = async <T>(tabId: string, run: () => Promise<T>): Promise<T> => {
    remotePointerDepthByTab.set(tabId, (remotePointerDepthByTab.get(tabId) ?? 0) + 1);
    try {
      return await run();
    } finally {
      const depth = (remotePointerDepthByTab.get(tabId) ?? 1) - 1;
      if (depth > 0) remotePointerDepthByTab.set(tabId, depth);
      else remotePointerDepthByTab.delete(tabId);
    }
  };

  const isAgentInjectingInput = (tabId: string): boolean => (agentInjectionDepthByTab.get(tabId) ?? 0) > 0;

  /** A press now may be the agent's or a remote person's own: only one outside these is the local person's. */
  const mayPressForOthers = (tabId: string): boolean => {
    if ((agentPointerDepthByTab.get(tabId) ?? 0) > 0 || remotePointerDepthByTab.has(tabId)) return true;
    const grace = agentGraceByTab.get(tabId);
    return grace !== undefined && port.now() < grace.expiresAt && (grace.kind === "any" || grace.kind === "pointer");
  };

  const isSuppressedByAgentInput = (tabId: string, wc: Electron.WebContents, raw: unknown): boolean => {
    if (isAgentInjectingInput(tabId)) return true;
    if (consumeEchoFrom(agentEchoesByTab, tabId, wc, raw)) return true;
    const grace = agentGraceByTab.get(tabId);
    if (!grace) return false;
    const at = seenAt(raw);
    if (port.now() >= grace.expiresAt + REMOTE_ECHO_INFLIGHT_MAX_MS) agentGraceByTab.delete(tabId);
    if (at >= grace.expiresAt || at + SEEN_AT_SLACK_MS < grace.startedAt) return false;
    if (grace.kind === "any" || raw === undefined) return true;
    if (typeof raw === "object" && raw !== null) {
      const payloadKind = (raw as Record<string, unknown>)["kind"];
      if (grace.kind === "pointer" && payloadKind === "pointer") return true;
      if (grace.kind === "wheel" && payloadKind === "wheel") return true;
      if (grace.kind === "key" && (payloadKind === "key" || payloadKind === "composition")) return true;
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
  const withAgentInputInjection = async <T>(
    tabId: string,
    run: () => Promise<T>,
    options?: AgentInputInjectionOptions,
  ): Promise<T> => {
    const depth = agentInjectionDepthByTab.get(tabId) ?? 0;
    if (depth === 0) keyboardShield?.agentActed(tabId);
    agentInjectionDepthByTab.set(tabId, depth + 1);
    const kind: AgentInputKind = options?.kind ?? options?.echo?.kind ?? "any";
    const pointer = kind === "any" || kind === "pointer" ? 1 : 0;
    agentPointerDepthByTab.set(tabId, (agentPointerDepthByTab.get(tabId) ?? 0) + pointer);
    const injectionStartedAt = port.now();
    const webContentsId = store.get().get(tabId)?.webContentsId;
    const wc =
      options?.wc ??
      (webContentsId != null ? port.fromId(webContentsId) : deps.resolvePopup?.(tabId)?.webContents);
    if (depth === 0 && wc && !wc.isDestroyed()) {
      applyIgnoreMenuShortcuts(wc, true);
    }
    let echoEntry: { readonly echo: RemoteInputEcho; expiresAt: number; readonly createdAt?: number } | undefined;
    if (options?.echo) {
      const now = port.now();
      let entries = agentEchoesByTab.get(tabId);
      if (!entries) {
        entries = [];
        agentEchoesByTab.set(tabId, entries);
      }
      while (entries.length > 0 && (entries[0]?.expiresAt ?? 0) <= now - REMOTE_ECHO_INFLIGHT_MAX_MS) entries.shift();
      // Coalesce repeated agent wheel dispatches near the same point so throttled guestPreload wheel reports do not leave stale echoes.
      const wheelEcho = options.echo.kind === "wheel" ? options.echo : undefined;
      const existingWheel = wheelEcho
        ? entries.find(
            (item) =>
              item.echo.kind === "wheel" &&
              Math.abs(item.echo.x - wheelEcho.x) <= 4 &&
              Math.abs(item.echo.y - wheelEcho.y) <= 4,
          )
        : undefined;
      if (existingWheel) {
        existingWheel.expiresAt = now + REMOTE_ECHO_INFLIGHT_MAX_MS;
        echoEntry = existingWheel;
      } else {
        echoEntry = { echo: options.echo, expiresAt: now + REMOTE_ECHO_INFLIGHT_MAX_MS, createdAt: now };
        entries.push(echoEntry);
        if (entries.length > MAX_AGENT_ECHO_ENTRIES) entries.shift();
      }
    }
    let succeeded = false;
    try {
      // A frozen page would hold the injected events until something resumed it.
      if (wc && !wc.isDestroyed()) await deps.wakeForAgentInput?.(tabId, wc);
      const result = await run();
      succeeded = true;
      return result;
    } finally {
      const remaining = (agentInjectionDepthByTab.get(tabId) ?? 1) - 1;
      if (remaining > 0) agentInjectionDepthByTab.set(tabId, remaining);
      else agentInjectionDepthByTab.delete(tabId);
      const pointers = (agentPointerDepthByTab.get(tabId) ?? 0) - pointer;
      if (pointers > 0) agentPointerDepthByTab.set(tabId, pointers);
      else agentPointerDepthByTab.delete(tabId);
      const now = port.now();
      if (echoEntry) {
        const current = agentEchoesByTab.get(tabId);
        if (current) {
          const idx = current.indexOf(echoEntry);
          if (idx !== -1) {
            if (succeeded) {
              echoEntry.expiresAt = now + AGENT_INPUT_ECHO_TTL_MS;
            } else {
              current.splice(idx, 1);
              if (current.length === 0) agentEchoesByTab.delete(tabId);
            }
          }
        }
      }
      if (options?.echo?.kind === "pointer" || options?.presses) keyboardShield?.pressLanded(tabId);
      if (succeeded) {
        const existing = agentGraceByTab.get(tabId);
        const activeKind = existing && existing.expiresAt > now ? existing.kind : undefined;
        agentGraceByTab.set(tabId, {
          expiresAt: Math.max(existing?.expiresAt ?? 0, now + AGENT_INPUT_RELEASE_GRACE_MS),
          kind: mergeAgentInputKind(activeKind, kind),
          startedAt: existing && existing.expiresAt > now ? Math.min(existing.startedAt, injectionStartedAt) : injectionStartedAt,
        });
      }
    }
  };
  const syncMenuShortcuts = (contents: Electron.WebContents, input: Electron.Input): void => {
    if (input.type !== "keyDown" || (!input.meta && !input.control && isImeComposingInput(input))) return;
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

  const forwardedCommandOf = (input: Electron.Input) =>
    findForwardedShortcut({
      key: input.key,
      code: input.code,
      metaKey: input.meta,
      ctrlKey: input.control,
      shiftKey: input.shift,
      altKey: input.alt,
    });

  /** Installs the guest's input listeners for one attachment; the returned function removes them. */
  const attach = (tabId: string, wc: Electron.WebContents): (() => void) => {
    let humanInputTimer: unknown;
    let humanInputDeadline = 0;
    let listening = true;
    applyIgnoreMenuShortcuts(wc, true);
    const publishHumanController = (controller: "human" | "none", force = false): void => {
      const now = port.now();
      const current = store.get().get(tabId);
      if (!current) {
        // Managed popups live outside TabStore; track their human controller state and notify subscribers.
        if (controller === "human") {
          if (!listening || (port.fromId(wc.id) !== wc && deps.resolvePopup?.(tabId)?.webContents !== wc)) return;
          if (popupHumanTabs.has(tabId)) return;
          popupHumanTabs.add(tabId);
          emitPopupController(tabId, "human");
        } else {
          if (!popupHumanTabs.has(tabId)) return;
          if (!force && (humanInputDeadline > now || explicitHumanTakeoverTabs.has(tabId))) return;
          popupHumanTabs.delete(tabId);
          emitPopupController(tabId, "none");
        }
        return;
      }
      if (
        current.webContentsId !== wc.id ||
        (controller === "human"
          ? !listening || port.fromId(wc.id) !== wc
          : current.controller !== "human" ||
            (!force && (humanInputDeadline > now || explicitHumanTakeoverTabs.has(tabId))))
      )
        return;
      if (current.controller === controller) return;
      const state = { ...current, controller, updatedAt: store.nowIso() };
      store.set(tabId, state);
      store.emitIfCurrent(tabId, state);
    };
    const cancelTimer = (): void => {
      if (humanInputTimer !== undefined) port.clearTimeout(humanInputTimer);
      humanInputTimer = undefined;
      humanInputDeadline = 0;
    };
    const waitForIdle = (delayMs: number) => {
      humanInputTimer = port.setTimeout(() => {
        if (explicitHumanTakeoverTabs.has(tabId)) {
          humanInputTimer = undefined;
          return;
        }
        const remaining = humanInputDeadline - port.now();
        if (remaining > 0) {
          waitForIdle(remaining);
          return;
        }
        humanInputTimer = undefined;
        // Publish "none" before clearing incidentalHumanTabs so AutomationPorts can verify
        // whether this ordinary human episode may auto-return with a fresh observe().
        publishHumanController("none");
        incidentalHumanTabs.delete(tabId);
        typingEpisodeTabs.delete(tabId);
      }, delayMs);
    };
    const handleHumanInput = (raw?: unknown): void => {
      if (!listening) return;
      const payloadKind =
        typeof raw === "object" && raw !== null ? (raw as Record<string, unknown>)["kind"] : undefined;
      if (payloadKind === "pointer") keyboardShield?.personPressed(tabId);
      if (explicitHumanTakeoverTabs.has(tabId)) {
        incidentalHumanTabs.delete(tabId);
        typingEpisodeTabs.delete(tabId);
        publishHumanController("human");
        return;
      }
      const isTypingOrComposition = payloadKind === "key" || payloadKind === "composition";
      if (isTypingOrComposition) typingEpisodeTabs.add(tabId);
      // BR-COOP-01: Ordinary clicking/typing/composition stays collaborative auto-resume (no forced
      // hand-back). Simple clicks yield 750ms; keyboard typing / IME composition yields 3000ms.
      // Only explicit Take over (`setExplicitHumanTakeover(tabId, true)`) stays sticky.
      incidentalHumanTabs.add(tabId);
      const idleMs = typingEpisodeTabs.has(tabId) ? HUMAN_TYPING_IDLE_MS : HUMAN_INPUT_IDLE_MS;
      humanInputDeadline = port.now() + idleMs;
      if (humanInputTimer === undefined) waitForIdle(idleMs);
      publishHumanController("human");
    };
    tabControlHooks.set(tabId, {
      publish: publishHumanController,
      cancelTimer,
      isTimerActive: () => humanInputTimer !== undefined,
    });
    const humanInput = (_event: unknown, raw?: unknown): void => {
      if (isComposingHumanKeyPayload(raw)) return;
      if (isSuppressedByAgentInput(tabId, wc, raw)) return;
      if (consumeRemoteEcho(tabId, wc, raw)) return;
      // A composition is not dropped: it bypasses before-input-event, so the agent must hear that text reached its page.
      const kind = (raw as { readonly kind?: unknown } | undefined)?.kind;
      if (kind === "key" && keyboardShield?.stoppedKeysAt(tabId, seenAt(raw))) return;
      if (kind === "wheel" && keyboardShield?.letsScroll(tabId)) return;
      handleHumanInput(raw);
    };
    const onBlur = (): void => {
      if (!wc.isDestroyed()) applyIgnoreMenuShortcuts(wc, true);
      if (!explicitHumanTakeoverTabs.has(tabId)) keyboardShield?.pageBlurred(tabId);
    };
    // Chromium navigates the outermost WebContents (the host app) on thumb buttons, even from guest iframes.
    const pointerGuard = createBackgroundPointerGuard({ platform: hostPlatform, inBackground: () => port.windowInBackground?.(wc) === true });
    const beforeMouse = (event: Electron.Event, mouse: Electron.MouseInputEvent): void => {
      const agent = isAgentInjectingInput(tabId);
      if (pointerGuard.swallows(mouse, agent || remotePointerDepthByTab.has(tabId))) {
        event.preventDefault();
        return;
      }
      if (mouse.type === "mouseDown" && keyboardShield?.isHeldByAgent(tabId) && !mayPressForOthers(tabId)) {
        // Taken here, before the guest reports the press: an agent step in between would otherwise undo it, and a press in an
        // embedded frame is never reported.
        handleHumanInput({ kind: "pointer" });
      }
      if (agent) return;
      // Managed popups intentionally load without guestPreload; capture human pointer/wheel events in main.
      if (!store.get().get(tabId)) {
        const rawMouse =
          mouse.type === "mouseDown"
            ? { kind: "pointer", x: mouse.x, y: mouse.y, button: mouse.button === "right" ? 2 : mouse.button === "middle" ? 1 : 0, sentAt: wallNow() }
            : mouse.type === "mouseWheel"
              ? { kind: "wheel", x: mouse.x, y: mouse.y, sentAt: wallNow() }
              : null;
        if (rawMouse && !isSuppressedByAgentInput(tabId, wc, rawMouse) && !consumeRemoteEcho(tabId, wc, rawMouse)) {
          handleHumanInput(rawMouse);
        }
      }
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
      // Electron raises this event only for keys of this machine's keyboard: the agent's go over CDP or skipIfUnhandled widget
      // input, which skip it. So a shielded tab stops every key here, also while the agent is typing.
      if (keyboardShield?.shields(tabId)) {
        event.preventDefault();
        const host = wc.hostWebContents;
        const forwarded = input.type === "keyDown" && !input.isAutoRepeat && forwardedCommandOf(input);
        if (forwarded && host && !host.isDestroyed()) forwardPreviewCommand(host, forwarded.command);
        return;
      }
      if (isAgentInjectingInput(tabId)) return;
      // The guest preload does not run in embedded frames, so typing there is counted here.
      if (input.type === "keyDown" && keyboardShield?.isHeldByAgent(tabId)) {
        handleHumanInput({ kind: isImeComposingInput(input) ? "composition" : "key" });
      }
      // Managed popups intentionally load without guestPreload; capture human keydowns in main.
      if (!store.get().get(tabId) && input.type === "keyDown") {
        const rawKey = isImeComposingInput(input)
          ? { kind: "composition", sentAt: wallNow() }
          : { kind: "key", key: input.key, code: input.code, sentAt: wallNow() };
        if (!isSuppressedByAgentInput(tabId, wc, rawKey) && !consumeRemoteEcho(tabId, wc, rawKey)) {
          handleHumanInput(rawKey);
        }
      }
      const imeComposing = isImeComposingInput(input);
      // Plain/unmodified keys during IME composition stay untouched; Cmd/Ctrl chords still forward app shortcuts.
      if (!input.meta && !input.control && imeComposing) return;
      syncMenuShortcuts(wc, input);
      const host = wc.hostWebContents;
      const forwarded =
        input.type === "keyDown" &&
        host &&
        !host.isDestroyed() &&
        holdsKeyboardFocus(wc) &&
        forwardedCommandOf(input);
      if (forwarded && host) {
        if (pageFirstShortcuts.has(forwarded.command)) return;
        event.preventDefault();
        if (!input.isAutoRepeat) forwardPreviewCommand(host, forwarded.command);
        return;
      }
      // The guest ignores menu shortcuts, so without this the chord did nothing; consumed here it never reaches the
      // app's View > Force Reload either. A held chord reloads once and its repeats stay consumed.
      if (isPreviewHardReloadShortcut(input, hostPlatform)) {
        event.preventDefault();
        if (input.isAutoRepeat) return;
        try {
          attempt({ operation: "shortcut.hardReload", tabId, webContentsId: wc.id }, () => wc.reloadIgnoringCache());
        } catch {
          // Ignore transient reload errors on closing guests.
        }
        return;
      }
      if ((!imeComposing || input.meta || input.control) && isPreviewRefreshShortcut(input, hostPlatform)) {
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
      agentInjectionDepthByTab.delete(tabId);
      agentPointerDepthByTab.delete(tabId);
      keyboardShield?.forget(tabId);
      agentGraceByTab.delete(tabId);
      agentEchoesByTab.delete(tabId);
      incidentalHumanTabs.delete(tabId);
      typingEpisodeTabs.delete(tabId);
      explicitHumanTakeoverTabs.delete(tabId);
      tabControlHooks.delete(tabId);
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
      publishHumanController("none", true);
      popupHumanTabs.delete(tabId);
    };
  };

  return {
    attach,
    noteRemoteInput,
    withRemotePointerInput,
    withAgentInputInjection,
    isAgentInjectingInput,
    isIncidentalHumanInput: (tabId: string): boolean =>
      incidentalHumanTabs.has(tabId) && !explicitHumanTakeoverTabs.has(tabId),
    isExplicitHumanTakeover: (tabId: string): boolean => explicitHumanTakeoverTabs.has(tabId),
    isHumanControlling: (tabId: string): boolean =>
      explicitHumanTakeoverTabs.has(tabId) || incidentalHumanTabs.has(tabId) || popupHumanTabs.has(tabId),
    subscribePopupController: (listener: (tabId: string, controller: "human" | "none") => void): (() => void) => {
      popupControllerListeners.add(listener);
      return () => {
        popupControllerListeners.delete(listener);
      };
    },
    setExplicitHumanTakeover: (tabId: string, active: boolean): void => {
      const hook = tabControlHooks.get(tabId);
      if (active) {
        explicitHumanTakeoverTabs.add(tabId);
        incidentalHumanTabs.delete(tabId);
        typingEpisodeTabs.delete(tabId);
        hook?.cancelTimer();
        if (hook) {
          hook.publish("human", true);
        } else {
          const current = store.get().get(tabId);
          if (current && current.controller !== "human") {
            const state = { ...current, controller: "human" as const, updatedAt: store.nowIso() };
            store.set(tabId, state);
            store.emitIfCurrent(tabId, state);
          }
        }
        keyboardShield?.sync(tabId);
      } else {
        explicitHumanTakeoverTabs.delete(tabId);
        if (hook) {
          if (!hook.isTimerActive()) hook.publish("none", true);
        } else {
          const current = store.get().get(tabId);
          if (current && current.controller === "human") {
            const state = { ...current, controller: "none" as const, updatedAt: store.nowIso() };
            store.set(tabId, state);
            store.emitIfCurrent(tabId, state);
          }
        }
        keyboardShield?.handedBack(tabId);
      }
    },
    syncMenuShortcuts,
    setForwardedShortcuts: (shortcuts: ReadonlyArray<PreviewForwardedShortcut>): void => {
      forwardedShortcuts = shortcuts;
    },
  };
};
