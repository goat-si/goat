// Paired-person interactive browser takeover & input for Electron desktop agent tabs.
//
// Ported from GOAT 1:
// - `apps/server/src/preview/ServerBrowserViewerInput.ts:10-49,106-124` (EDITABLE_AT_POINT_SCRIPT,
//   editingCommand, releaseViewerInput)
// - `apps/server/src/preview/ServerBrowserClipboard.ts:107-133` (dispatchViewerKey)
// - `apps/server/src/preview/ServerBrowser.ts:2169-2280` (dispatchViewerInput)
//
// Structurally invoked ONLY from host `ScreenTabRequest::Human*` frames (never from MCP/agents).
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import {
  refusal,
  type AgentTabRef,
  type AutomationController,
  type AutomationRefusal,
} from "./AutomationPort.ts";
import type { AutomationCdpSession, AutomationTabSource } from "./AutomationPorts.ts";
import { GuestInputRefusedError } from "./AutomationHeldInput.ts";
import { canonicalLoopbackOrigin } from "./egressGuard.ts";

/**
 * Editable-element hit-test at CSS coordinates `(x, y)` traversing open Shadow DOM roots
 * (GOAT 1 `apps/server/src/preview/ServerBrowserViewerInput.ts:10-25`).
 */
export const EDITABLE_AT_POINT_SCRIPT = `(x, y) => {
  let element = document.elementFromPoint(x, y);
  while (element && element.shadowRoot) {
    const inner = element.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === element) break;
    element = inner;
  }
  if (element && element.tagName === "LABEL" && element.control) element = element.control;
  if (!element) return false;
  if (element.tagName === "IFRAME" || element.tagName === "FRAME") return true;
  if (element.isContentEditable) return true;
  if (element.tagName === "TEXTAREA") return !element.disabled && !element.readOnly;
  if (element.tagName !== "INPUT") return false;
  const nonText = ["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"];
  return !nonText.includes(element.type) && !element.disabled && !element.readOnly;
}`;

const PROBE_WORLD_NAME = "goat2-live-probe";
const MAX_TEXT_CHARS = 10_000;
/** Thrown right before an input goes out when the remote person no longer controls the tab: nothing was sent. */
const CONTROL_LOST: Error = new Error("The remote person no longer controls this tab.");

export type LiveViewInputEventPayload =
  | {
      readonly type: "mouse";
      readonly action: "move" | "down" | "up";
      readonly x: number;
      readonly y: number;
      readonly button: "none" | "left" | "middle" | "right";
      readonly buttons: number;
      readonly clickCount: number;
      readonly modifiers: number;
    }
  | {
      readonly type: "wheel";
      readonly x: number;
      readonly y: number;
      readonly deltaX: number;
      readonly deltaY: number;
      readonly modifiers: number;
    }
  | {
      readonly type: "key";
      readonly action: "down" | "up";
      readonly key: string;
      readonly code: string;
      readonly keyCode?: number;
      readonly text?: string;
      readonly modifiers: number;
    }
  | { readonly type: "text"; readonly text: string }
  | { readonly type: "probe"; readonly x: number; readonly y: number }
  | { readonly type: "history"; readonly direction: "back" | "forward" }
  | { readonly type: "reload"; readonly ignoreCache?: boolean };

export interface HumanTakeControlResult {
  readonly viewportWidth?: number;
  readonly viewportHeight?: number;
}

export interface HumanInputResult {
  readonly editable?: boolean;
}

/**
 * Editing command mapping for Cmd/Ctrl shortcuts (GOAT 1 `ServerBrowserViewerInput.ts:30-49`).
 */
export function editingCommand(key: string, modifiers: number): { readonly commands: ReadonlyArray<string> } | null {
  const modifier = modifiers & 0b0111;
  if (modifier !== 2 && modifier !== 4) return null;
  const lower = key.toLowerCase();
  const command =
    lower === "c"
      ? "copy"
      : lower === "x"
        ? "cut"
        : modifier !== 4
          ? null
          : lower === "a"
            ? "selectAll"
            : lower === "z"
              ? modifiers & 8
                ? "redo"
                : "undo"
              : null;
  return command ? { commands: [command] } : null;
}

/**
 * Rejects dangerous host/window/DevTools shortcuts before dispatching to the browser tab.
 * Checks `key`, `code`, and `keyCode` so macOS Alt-composed glyphs (e.g. Cmd+Opt+I -> "ˆ") and
 * crafted `Unidentified` payloads cannot bypass the guard.
 * Modifier bits (GOAT 1 `serverBrowserStream.ts:206-209`): Alt=1, Ctrl=2, Meta=4, Shift=8.
 */
export function isForbiddenLiveKey(
  key: string,
  modifiers: number,
  code?: string,
  keyCode?: number,
): boolean {
  const lower = key.toLowerCase();
  const normCode = (code ?? "").toLowerCase();
  if (lower === "f12" || normCode === "f12" || keyCode === 123) return true;
  const alt = (modifiers & 1) !== 0;
  const ctrl = (modifiers & 2) !== 0;
  const meta = (modifiers & 4) !== 0;
  const shift = (modifiers & 8) !== 0;
  if (alt && (lower === "f4" || normCode === "f4" || keyCode === 115)) return true;
  if (
    meta &&
    (lower === "q" ||
      lower === "w" ||
      lower === "n" ||
      lower === "h" ||
      lower === "m" ||
      lower === "," ||
      normCode === "keyq" ||
      normCode === "keyw" ||
      normCode === "keyn" ||
      normCode === "keyh" ||
      normCode === "keym" ||
      normCode === "comma" ||
      keyCode === 81 ||
      keyCode === 87 ||
      keyCode === 78 ||
      keyCode === 72 ||
      keyCode === 77 ||
      keyCode === 188)
  ) {
    return true;
  }
  if (
    (meta || ctrl) &&
    (shift || alt) &&
    (lower === "i" ||
      lower === "j" ||
      lower === "c" ||
      normCode === "keyi" ||
      normCode === "keyj" ||
      normCode === "keyc" ||
      keyCode === 73 ||
      keyCode === 74 ||
      keyCode === 67)
  ) {
    return true;
  }
  return false;
}

export interface LiveControlAgentTab {
  readonly threadKey: string;
  readonly generation: number;
  controller: AutomationController;
  remoteHumanTakeover?: boolean;
  authorizedLoopbackOrigin: string | null;
  inFlightAgentNavOrigin: string | null;
  closed: boolean;
}

export interface AutomationLiveControlContext {
  readonly threadKey: string;
  readonly tabs: AutomationTabSource;
  readonly agentTabs: Map<string, LiveControlAgentTab>;
  readonly getSession: (runtimeTabId: string) => Promise<AutomationCdpSession | null>;
  readonly isDisposed: () => boolean;
  /** A person acts on the tab from a paired device. */
  readonly onTouch?: (runtimeTabId: string) => void;
  readonly emitState: (runtimeTabId: string, tab: LiveControlAgentTab, state: DesktopPreviewTabState) => void;
  readonly validateNavigationUrl?: (url: string) => Promise<{ readonly normalized: string } | AutomationRefusal>;
  readonly onAfterNavigate?: (runtimeTabId: string) => Promise<void>;
}

interface HeldInputState {
  readonly pressedKeys: Map<string, { readonly key: string; readonly code: string }>;
  readonly pressedButtons: Map<"left" | "middle" | "right", { readonly x: number; readonly y: number }>;
}

async function readViewportCssSize(session: AutomationCdpSession): Promise<HumanTakeControlResult> {
  try {
    const raw = (await session.send("Page.getLayoutMetrics", {})) as {
      readonly cssVisualViewport?: { readonly clientWidth?: number; readonly clientHeight?: number };
      readonly visualViewport?: { readonly clientWidth?: number; readonly clientHeight?: number };
    } | null;
    const vp = raw?.cssVisualViewport ?? raw?.visualViewport;
    const w = typeof vp?.clientWidth === "number" && Number.isFinite(vp.clientWidth) ? Math.round(vp.clientWidth) : 0;
    const h = typeof vp?.clientHeight === "number" && Number.isFinite(vp.clientHeight) ? Math.round(vp.clientHeight) : 0;
    if (w >= 1 && w <= 16_384 && h >= 1 && h <= 16_384) {
      return { viewportWidth: w, viewportHeight: h };
    }
  } catch {
    // Ignore optional viewport probe failures.
  }
  return {};
}

async function probeEditableIsolated(session: AutomationCdpSession, x: number, y: number): Promise<boolean> {
  const tree = (await session.send("Page.getFrameTree", {})) as {
    readonly frameTree?: { readonly frame?: { readonly id?: string } };
  } | null;
  const frameId = tree?.frameTree?.frame?.id;
  if (typeof frameId !== "string" || frameId.length === 0) return false;
  const world = (await session.send("Page.createIsolatedWorld", {
    frameId,
    worldName: PROBE_WORLD_NAME,
  })) as { readonly executionContextId?: number } | null;
  if (typeof world?.executionContextId !== "number") return false;
  const evaluated = (await session.send("Runtime.evaluate", {
    contextId: world.executionContextId,
    expression: `(${EDITABLE_AT_POINT_SCRIPT})(${Math.round(x)}, ${Math.round(y)})`,
    returnByValue: true,
  })) as { readonly result?: { readonly value?: unknown } } | null;
  return evaluated?.result?.value === true;
}

export function createAutomationLiveControl(ctx: AutomationLiveControlContext) {
  const heldByTab = new Map<string, HeldInputState>();
  const opQueueByTab = new Map<string, Promise<unknown>>();

  /** Per-tab FIFO serialization chain (port of GOAT 1 `ServerBrowser.ts:2490-2522`). */
  const enqueueTab = <T>(tabId: string, run: () => Promise<T>): Promise<T> => {
    const prev = opQueueByTab.get(tabId) ?? Promise.resolve();
    const next = prev.catch(() => undefined).then(run);
    opQueueByTab.set(tabId, next);
    void next.finally(() => {
      if (opQueueByTab.get(tabId) === next) opQueueByTab.delete(tabId);
    });
    return next;
  };

  const heldFor = (tabId: string): HeldInputState => {
    let entry = heldByTab.get(tabId);
    if (!entry) {
      entry = { pressedKeys: new Map(), pressedButtons: new Map() };
      heldByTab.set(tabId, entry);
    }
    return entry;
  };

  const resolveOwnedTab = (
    ref: AgentTabRef,
  ): { readonly tab: LiveControlAgentTab; readonly state: DesktopPreviewTabState } | AutomationRefusal => {
    if (ctx.isDisposed()) return refusal("disconnected", "This automation port was disposed.");
    if (ref.threadId !== ctx.threadKey) return refusal("not_owner", `Tab ${ref.tabId} is not this thread's.`);
    const tab = ctx.agentTabs.get(ref.tabId);
    const state = ctx.tabs.state(ref.tabId);
    if (tab === undefined || tab.threadKey !== ctx.threadKey) {
      return refusal(tab ? "not_owner" : "tab_closed", `Tab ${ref.tabId} is not an open agent tab of this thread.`);
    }
    if (tab.closed || state === null) return refusal("tab_closed", `Tab ${ref.tabId} is closed.`);
    if (tab.generation !== ref.generation) {
      return refusal("stale_generation", `Tab ${ref.tabId} is at generation ${tab.generation}, not ${ref.generation}.`);
    }
    ctx.onTouch?.(ref.tabId);
    return { tab, state };
  };

  const sendPointer = (tabId: string, session: AutomationCdpSession, params: Record<string, unknown>): Promise<unknown> => {
    const send = () => session.send("Input.dispatchMouseEvent", params);
    return ctx.tabs.withRemotePointerInput ? ctx.tabs.withRemotePointerInput(tabId, send) : send();
  };

  /**
   * Sends a key or text the way the agent's own keys go: straight to the page of a <webview> the desktop does not
   * focus, because root CDP keys would reach the embedding window. `dispatchDirectInput` answers false when CDP is the
   * right way. When it refuses, nothing may be sent through CDP instead.
   */
  const sendKeyInput = async (
    tabId: string,
    session: AutomationCdpSession,
    method: "Input.dispatchKeyEvent" | "Input.insertText",
    params: Record<string, unknown>,
    admit?: () => void,
  ): Promise<void> => {
    admit?.();
    if (ctx.tabs.dispatchDirectInput && (await ctx.tabs.dispatchDirectInput(tabId, method, params, admit))) return;
    admit?.();
    await session.send(method, params);
  };

  /** Releases all held keys and mouse buttons on `session` (port of GOAT 1 `ServerBrowserViewerInput.ts:106-124`). */
  const releaseHeldInput = async (tabId: string, session: AutomationCdpSession | null): Promise<void> => {
    const held = heldByTab.get(tabId);
    if (!held) return;
    heldByTab.delete(tabId);
    if (!session) return;
    for (const { key, code } of held.pressedKeys.values()) {
      // The control that pressed them may be gone: a release always goes out.
      await sendKeyInput(tabId, session, "Input.dispatchKeyEvent", { type: "keyUp", key, code }).catch(() => undefined);
    }
    for (const [button, point] of held.pressedButtons) {
      await sendPointer(tabId, session, {
        type: "mouseReleased",
        button,
        x: point.x,
        y: point.y,
        buttons: 0,
        clickCount: 1,
      }).catch(() => undefined);
    }
  };

  return {
    forgetTab(runtimeTabId: string): void {
      heldByTab.delete(runtimeTabId);
    },

    releaseHeldOnLocalTakeover(runtimeTabId: string): Promise<void> {
      return enqueueTab(runtimeTabId, async () => {
        const session = await ctx.getSession(runtimeTabId).catch(() => null);
        await releaseHeldInput(runtimeTabId, session);
      });
    },

    disposeAll(): Promise<void> {
      const ownedRemoteTabs: Array<[string, LiveControlAgentTab]> = [];
      for (const [runtimeTabId, tab] of ctx.agentTabs) {
        if (tab.threadKey === ctx.threadKey && tab.remoteHumanTakeover === true) {
          tab.remoteHumanTakeover = false;
          const liveState = ctx.tabs.state(runtimeTabId);
          if (!tab.closed && liveState !== null && liveState.controller !== "human" && tab.controller === "human") {
            tab.controller = "agent";
          }
          ownedRemoteTabs.push([runtimeTabId, tab]);
        }
      }
      return Promise.all(
        ownedRemoteTabs.map(([runtimeTabId]) =>
          enqueueTab(runtimeTabId, async () => {
            const session = await ctx.getSession(runtimeTabId).catch(() => null);
            await releaseHeldInput(runtimeTabId, session);
          }),
        ),
      ).then(() => undefined);
    },

    humanTakeControl(ref: AgentTabRef): Promise<HumanTakeControlResult | AutomationRefusal> {
      return enqueueTab(ref.tabId, async () => {
        const resolved = resolveOwnedTab(ref);
        if ("kind" in resolved) return resolved;
        const { tab, state } = resolved;
        // Never hijack a tab already controlled by the local desktop user (Rules 1 & 4).
        if (state.controller === "human" || (tab.controller === "human" && tab.remoteHumanTakeover !== true)) {
          return refusal("user_in_control", "The person at the desktop has control of this tab.");
        }
        tab.remoteHumanTakeover = true;
        tab.controller = "human";
        ctx.emitState(ref.tabId, tab, state);
        const session = await ctx.getSession(ref.tabId);
        return session ? readViewportCssSize(session) : {};
      });
    },

    humanReleaseControl(ref: AgentTabRef): Promise<HumanTakeControlResult | AutomationRefusal> {
      return enqueueTab(ref.tabId, async () => {
        const resolved = resolveOwnedTab(ref);
        if ("kind" in resolved) {
          heldByTab.delete(ref.tabId);
          return resolved;
        }
        const { tab } = resolved;
        const session = await ctx.getSession(ref.tabId);
        await releaseHeldInput(ref.tabId, session);
        const wasRemote = tab.remoteHumanTakeover === true;
        tab.remoteHumanTakeover = false;
        const currentState = ctx.tabs.state(ref.tabId);
        if (wasRemote && tab.controller === "human" && currentState !== null && currentState.controller !== "human") {
          tab.controller = "agent";
          ctx.emitState(ref.tabId, tab, currentState);
        }
        return session ? readViewportCssSize(session) : {};
      });
    },

    humanInput(
      ref: AgentTabRef,
      event: LiveViewInputEventPayload,
    ): Promise<HumanInputResult | AutomationRefusal> {
      return enqueueTab(ref.tabId, async () => {
        const resolved = resolveOwnedTab(ref);
        if ("kind" in resolved) return resolved;
        const { tab } = resolved;
        if (tab.remoteHumanTakeover !== true || tab.controller !== "human") {
          return refusal("not_in_control", "Take control before sending live-view input.");
        }
        if (event.type === "key" && isForbiddenLiveKey(event.key, event.modifiers, event.code, event.keyCode)) {
          return refusal("params_not_allowed", "That shortcut is blocked in remote live view.");
        }
        if (event.type === "history") {
          if (event.direction === "back") await ctx.tabs.goBack(ref.tabId);
          else await ctx.tabs.goForward(ref.tabId);
          return {};
        }
        // The guest reloads itself: a CDP Page.reload on a <webview> guest reloads the embedding window.
        if (event.type === "reload") {
          if (!ctx.tabs.reload) return refusal("unavailable", "Reload is not wired on this desktop build.");
          await ctx.tabs.reload(ref.tabId, event.ignoreCache === true);
          return {};
        }
        const session = await ctx.getSession(ref.tabId);
        if (!session) return refusal("unavailable", "Tab debugger session is unavailable.");
        if (session.devtoolsOpen?.()) return refusal("devtools_open", "DevTools holds this tab's debugger.");
        const held = heldFor(ref.tabId);
        // The session and the direct path answer later: the person at the desktop may have taken over meanwhile.
        const admit = () => {
          if (ctx.isDisposed() || ctx.agentTabs.get(ref.tabId) !== tab || tab.closed || tab.generation !== ref.generation ||
            tab.remoteHumanTakeover !== true || tab.controller !== "human") throw CONTROL_LOST;
        };
        const dispatch = async (): Promise<HumanInputResult> => { switch (event.type) {
          case "mouse": {
            const type =
              event.action === "down"
                ? "mousePressed"
                : event.action === "up"
                  ? "mouseReleased"
                  : "mouseMoved";
            const settleEcho =
              event.action === "down" && event.button !== "none"
                ? ctx.tabs.noteRemoteInput?.(ref.tabId, {
                    kind: "pointer",
                    x: event.x,
                    y: event.y,
                    button: event.button === "left" ? 0 : event.button === "middle" ? 1 : 2,
                  })
                : undefined;
            let dispatched = false;
            try {
              admit();
              await sendPointer(ref.tabId, session, {
                type,
                x: event.x,
                y: event.y,
                button: event.button,
                buttons: event.buttons,
                clickCount: event.clickCount,
                modifiers: event.modifiers,
              });
              dispatched = true;
            } finally {
              settleEcho?.(dispatched);
            }
            if (event.button !== "none") {
              if (event.action === "down") held.pressedButtons.set(event.button, { x: event.x, y: event.y });
              else if (event.action === "up") held.pressedButtons.delete(event.button);
            }
            return {};
          }
          case "wheel": {
            const settleEcho = ctx.tabs.noteRemoteInput?.(ref.tabId, {
              kind: "wheel",
              x: event.x,
              y: event.y,
            });
            let dispatched = false;
            try {
              admit();
              await sendPointer(ref.tabId, session, {
                type: "mouseWheel",
                x: event.x,
                y: event.y,
                deltaX: event.deltaX,
                deltaY: event.deltaY,
                modifiers: event.modifiers,
              });
              dispatched = true;
            } finally {
              settleEcho?.(dispatched);
            }
            return {};
          }
          case "key": {
            if (event.action === "up") {
              await sendKeyInput(ref.tabId, session, "Input.dispatchKeyEvent", {
                type: "keyUp",
                key: event.key,
                code: event.code,
                modifiers: event.modifiers,
              }, admit);
              held.pressedKeys.delete(event.code || event.key);
              return {};
            }
            const cmd = editingCommand(event.key, event.modifiers);
            const settleEcho = ctx.tabs.noteRemoteInput?.(ref.tabId, {
              kind: "key",
              key: event.key,
              code: event.code,
            });
            let dispatched = false;
            try {
              await sendKeyInput(ref.tabId, session, "Input.dispatchKeyEvent", {
                type: event.text ? "keyDown" : "rawKeyDown",
                key: event.key,
                code: event.code,
                modifiers: event.modifiers,
                ...(event.text ? { text: event.text, unmodifiedText: event.text } : {}),
                ...(cmd ? cmd : {}),
                windowsVirtualKeyCode:
                  event.keyCode !== undefined
                    ? event.keyCode
                    : event.key.length === 1
                      ? event.key.toUpperCase().charCodeAt(0)
                      : 0,
              }, admit);
              dispatched = true;
            } finally {
              settleEcho?.(dispatched);
            }
            held.pressedKeys.set(event.code || event.key, { key: event.key, code: event.code });
            return {};
          }
          case "text":
            if (event.text.length > 0) {
              await sendKeyInput(ref.tabId, session, "Input.insertText", { text: event.text.slice(0, MAX_TEXT_CHARS) }, admit);
            }
            return {};
          case "probe":
            return { editable: await probeEditableIsolated(session, event.x, event.y) };
        } };
        try {
          return await dispatch();
        } catch (error) {
          if (error === CONTROL_LOST) {
            const now = resolveOwnedTab(ref);
            return "kind" in now ? now : refusal("not_in_control", "Control of this tab was taken back. Nothing was sent.");
          }
          if (error instanceof GuestInputRefusedError) return refusal("unavailable", error.message);
          throw error;
        }
      });
    },

    humanNavigate(
      ref: AgentTabRef,
      url: string,
      options?: { readonly deadlineAt?: number },
    ): Promise<HumanTakeControlResult | AutomationRefusal> {
      return enqueueTab(ref.tabId, async () => {
        const resolved = resolveOwnedTab(ref);
        if ("kind" in resolved) return resolved;
        const { tab, state } = resolved;
        // Never hijack a tab currently controlled by the local desktop user.
        if (state.controller === "human" || (tab.controller === "human" && tab.remoteHumanTakeover !== true)) {
          return refusal("user_in_control", "The person at the desktop has control of this tab.");
        }
        let targetUrl = url;
        if (ctx.validateNavigationUrl) {
          const checked = await ctx.validateNavigationUrl(url);
          if ("kind" in checked) return checked;
          targetUrl = checked.normalized;
        }
        const loopbackOrigin = canonicalLoopbackOrigin(targetUrl);
        tab.authorizedLoopbackOrigin = loopbackOrigin;
        tab.inFlightAgentNavOrigin = loopbackOrigin;
        try {
          await ctx.tabs.navigate(ref.tabId, targetUrl, options?.deadlineAt);
        } finally {
          if (tab.inFlightAgentNavOrigin === loopbackOrigin) tab.inFlightAgentNavOrigin = null;
          if (ctx.onAfterNavigate) await ctx.onAfterNavigate(ref.tabId);
        }
        const session = await ctx.getSession(ref.tabId).catch(() => null);
        return session ? readViewportCssSize(session) : {};
      });
    },
  };
}
