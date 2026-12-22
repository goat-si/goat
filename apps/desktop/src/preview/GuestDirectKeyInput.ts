// Direct widget keyboard & text input for unfocused embedded <webview> guests (BD-207; GOAT 1 GuestInput.ts:96-115,420-454):
// Root CDP Input.dispatchKeyEvent / Input.insertText follow window focus and are dropped on an
// unfocused <webview>. Routing main/same-origin frame keys through webContents.sendInputEvent with
// skipIfUnhandled: true (and rawKeyDown -> char("\r") -> keyUp for Enter) submits forms cleanly
// without stealing OS focus from the user's active thread. Measured on Electron 45.7.0: input sent to the root CDP
// target of an unfocused guest lands in the field focused in the embedding window, webContents.insertText crashes the
// guest while an out-of-process iframe has its focus, and that iframe's own CDP target takes text, keys and IME.
import { GuestInputRefusedError } from "./automation/AutomationHeldInput.ts";

export type GuestKeyboardEvent = Electron.KeyboardInputEvent & { readonly skipIfUnhandled: true };

export type GuestEditCommand = "selectAll" | "undo" | "redo" | "deleteBackward";

export interface GuestKeyPlan {
  readonly events: ReadonlyArray<GuestKeyboardEvent>;
  readonly commands: ReadonlyArray<GuestEditCommand>;
}

type ElectronModifier = NonNullable<Electron.InputEvent["modifiers"]>[number];

const CDP_MODIFIER_NAMES: ReadonlyArray<readonly [number, ElectronModifier]> = [
  [1, "alt"],
  [2, "control"],
  [4, "meta"],
  [8, "shift"],
];

const ELECTRON_KEY_CODES: Readonly<Record<string, string>> = {
  Enter: "Enter",
  Tab: "Tab",
  Backspace: "Backspace",
  Delete: "Delete",
  Escape: "Escape",
  " ": "Space",
  Space: "Space",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  Insert: "Insert",
  CapsLock: "CapsLock",
  NumLock: "NumLock",
  ScrollLock: "ScrollLock",
  PrintScreen: "PrintScreen",
  Shift: "Shift",
  Control: "Control",
  Alt: "Alt",
  Meta: "Meta",
};

const SAFE_EDIT_COMMANDS: ReadonlySet<string> = new Set<GuestEditCommand>([
  "selectAll",
  "undo",
  "redo",
  "deleteBackward",
]);

/** The focused <iframe> whose document scripts cannot read, looking through open shadow roots; null when there is none. */
const FOCUSED_OPAQUE_FRAME = `(() => {
  let doc = document;
  for (;;) {
    let active = doc.activeElement;
    while (active && active.shadowRoot && active.shadowRoot.activeElement) active = active.shadowRoot.activeElement;
    if (!active || (active.tagName !== "IFRAME" && active.tagName !== "FRAME")) return null;
    if (!active.contentDocument) return active;
    doc = active.contentDocument;
  }
})()`;

/** Checks whether the guest's focused document is in the main/same-origin frame tree. */
const SAME_ORIGIN_FOCUS_PROBE = `${FOCUSED_OPAQUE_FRAME} === null`;

const FOCUS_PROBE_WORLD_NAME = "goat2-focus-probe";
const MAX_FOCUS_FRAME_DEPTH = 8;

const SETTLE_MESSAGE_CHANNEL =
  "new Promise((resolve) => { const ch = new MessageChannel(); ch.port1.onmessage = () => resolve(0); ch.port2.postMessage(0); })";

function isSafeEditCommand(value: unknown): value is GuestEditCommand {
  return typeof value === "string" && SAFE_EDIT_COMMANDS.has(value);
}

function electronModifiers(mask: unknown): ElectronModifier[] {
  const bits = typeof mask === "number" ? mask : 0;
  return CDP_MODIFIER_NAMES.filter(([bit]) => (bits & bit) !== 0).map(([, name]) => name);
}

function electronKeyCode(key: unknown): string | null {
  if (typeof key !== "string" || key.length === 0) return null;
  if (Object.hasOwn(ELECTRON_KEY_CODES, key)) {
    return ELECTRON_KEY_CODES[key] ?? null;
  }
  if (/^F([1-9]|1\d|2[0-4])$/.test(key)) return key;
  return key.length === 1 && key >= "!" && key <= "~" ? key : null;
}

function isTypeableText(text: unknown): text is string {
  return (
    typeof text === "string" &&
    text.length > 0 &&
    Array.from(text).every((ch) => {
      const code = ch.charCodeAt(0);
      return code >= 0x20 && code !== 0x7f;
    })
  );
}

function charEvents(text: string, modifiers: ElectronModifier[]): GuestKeyboardEvent[] {
  return Array.from(text, (ch) => ({
    type: "char" as const,
    keyCode: ch,
    modifiers,
    skipIfUnhandled: true as const,
  }));
}

/** Converts CDP Input.dispatchKeyEvent params to Electron widget sendInputEvent items + safe edit commands. */
export function planGuestKeyboardEvents(params: Record<string, unknown>): GuestKeyPlan | null {
  const rawCommands = params["commands"] ?? [];
  if (!Array.isArray(rawCommands)) return null;
  const commands = rawCommands.filter(isSafeEditCommand);
  const modifiers = electronModifiers(params["modifiers"]);
  const type = params["type"];
  const key = params["key"];
  const text = params["text"];

  if (type === "char") {
    if (text === "\r" || text === "\n") {
      return { events: [{ type: "char", keyCode: "\r", modifiers, skipIfUnhandled: true }], commands };
    }
    return isTypeableText(text) ? { events: charEvents(text, modifiers), commands } : null;
  }
  if (type !== "keyDown" && type !== "rawKeyDown" && type !== "keyUp") return null;

  const keyCode = electronKeyCode(key);
  const isNamedKey = typeof key === "string" && key !== " " && key !== "Space" && Object.hasOwn(ELECTRON_KEY_CODES, key);

  if (type === "keyDown" && !isNamedKey && typeof text === "string" && text.length > 0) {
    if (!isTypeableText(text)) return null;
    const down: GuestKeyboardEvent[] =
      keyCode === null ? [] : [{ type: "rawKeyDown", keyCode, modifiers, skipIfUnhandled: true }];
    return { events: [...down, ...charEvents(text, modifiers)], commands };
  }

  if (keyCode === null) {
    const isCharKey = typeof key === "string" && Array.from(key).length === 1;
    return type === "keyUp" && isCharKey ? { events: [], commands } : null;
  }

  const primary: GuestKeyboardEvent = {
    type: type === "keyUp" ? "keyUp" : "rawKeyDown",
    keyCode,
    modifiers,
    skipIfUnhandled: true,
  };
  // Enter requires a char("\r") event after rawKeyDown so HTML <form> submission and newlines fire reliably. The plan
  // reads the Electron key code it sends: this is agent CDP input, with no user keyboard event or IME composition.
  const enterChar: GuestKeyboardEvent[] =
    type === "keyDown" && keyCode === "Enter" && (text === "\r" || text === "\n")
      ? [{ type: "char", keyCode: "\r", modifiers, skipIfUnhandled: true }]
      : [];
  return { events: [primary, ...enterChar], commands };
}

export type DirectKeyWebContents = Pick<
  Electron.WebContents,
  "getType" | "isDestroyed" | "isFocused" | "focusedFrame" | "sendInputEvent" | "insertText" | "selectAll" | "undo" | "redo" | "delete"
>;

export function isUnfocusedWebviewGuest(wc: Pick<Electron.WebContents, "getType" | "isDestroyed" | "isFocused" | "focusedFrame">): boolean {
  if (wc.isDestroyed()) return false;
  if (wc.getType() !== "webview") return false;
  return !wc.isFocused() || wc.focusedFrame === null;
}

type CdpSend = (method: string, params: Record<string, unknown>) => Promise<unknown>;

/** Sends to the CDP target of an out-of-process child frame; rejects for a frame the tab may not reach. */
export type GuestFrameSend = (method: string, params: Record<string, unknown>, frameId: string) => Promise<unknown>;

/**
 * The CDP target of the out-of-process iframe that has the guest's focus, or null when the focus is in the guest's
 * own process (an in-process frame of another origin still shares the guest's widget, so direct input reaches it).
 */
async function focusedFrameTarget(sendCdp: CdpSend, sendToFrame: GuestFrameSend): Promise<CdpSend | null> {
  let target: CdpSend | null = null;
  let send = sendCdp;
  let world: { readonly contextId?: number } = {};
  for (let depth = 0; depth < MAX_FOCUS_FRAME_DEPTH; depth += 1) {
    const found = (await send("Runtime.evaluate", { expression: FOCUSED_OPAQUE_FRAME, returnByValue: false, ...world })) as {
      readonly exceptionDetails?: unknown;
      readonly result?: { readonly objectId?: unknown };
    } | null;
    if (found === null || found.exceptionDetails !== undefined) throw new Error("focus probe failed");
    const objectId = found.result?.objectId;
    if (typeof objectId !== "string") return target;
    const described = (await send("DOM.describeNode", { objectId }).finally(() => send("Runtime.releaseObject", { objectId }).catch(() => undefined))) as {
      readonly node?: { readonly frameId?: unknown };
    };
    const frameId = described.node?.frameId;
    if (typeof frameId !== "string" || frameId.length === 0) throw new Error("focused frame has no id");
    // An isolated world can be made only for frames inside this target's own process.
    const inProcess = (await send("Page.createIsolatedWorld", { frameId, worldName: FOCUS_PROBE_WORLD_NAME }).catch(() => null)) as {
      readonly executionContextId?: unknown;
    } | null;
    if (typeof inProcess?.executionContextId === "number") {
      world = { contextId: inProcess.executionContextId };
      continue;
    }
    send = (method, params) => sendToFrame(method, params, frameId);
    target = send;
    world = {};
  }
  throw new Error("focused frame is nested too deep");
}

const DIRECT_INPUT_METHODS: ReadonlySet<string> = new Set(["Input.dispatchKeyEvent", "Input.insertText", "Input.imeSetComposition"]);

/**
 * Routes key, text and IME input to the document that has the focus inside an unfocused `<webview>` guest: through the
 * guest's widget, or through the CDP target of a focused out-of-process iframe (`sendToFrame`).
 * Returns `true` when delivered, or `false` when the guest is focused and the caller should use CDP. Input that cannot
 * reach the page throws GuestInputRefusedError, because CDP would hand it to the embedding window instead.
 */
export async function dispatchGuestDirectInput(
  wc: DirectKeyWebContents,
  sendCdp: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  method: string,
  params: Record<string, unknown>,
  /** Throws when the sender no longer admits this input (its lease ended while the focus probe answered). */
  admit?: () => void,
  sendToFrame?: GuestFrameSend,
): Promise<boolean> {
  if (!isUnfocusedWebviewGuest(wc)) return false;
  if (!DIRECT_INPUT_METHODS.has(method)) return false;

  // Widget input never reaches an out-of-process iframe: its own CDP target takes the input.
  let sameOriginFocus = true;
  try {
    const probe = (await sendCdp("Runtime.evaluate", {
      expression: SAME_ORIGIN_FOCUS_PROBE,
      returnByValue: true,
    })) as { readonly result?: { readonly value?: unknown } } | null;
    sameOriginFocus = probe?.result?.value !== false;
  } catch {
    // If probe fails on a closing or minimal guest, only proceed if guest is still alive.
    if (wc.isDestroyed()) return false;
  }
  if (!sameOriginFocus) {
    if (!sendToFrame) return false;
    const target = await focusedFrameTarget(sendCdp, sendToFrame).catch(() => {
      throw new GuestInputRefusedError("The focused field is in an embedded frame this tab cannot type into. Observe the page and target the field again. Nothing was sent.");
    });
    if (target) {
      admit?.();
      await target(method, params);
      return true;
    }
  }

  if (method === "Input.imeSetComposition") {
    // Clearing a composition is already true here: none can have started. A preview has no widget call to show it.
    if (params["text"] === "") return true;
    throw new GuestInputRefusedError("An IME composition cannot be shown in a tab that is not focused. Send the finished text with Input.insertText. Nothing was sent.");
  }

  if (method === "Input.insertText") {
    const text = typeof params["text"] === "string" ? params["text"] : "";
    if (typeof wc.insertText !== "function") return false;
    admit?.();
    await wc.insertText(text);
    return true;
  }

  const plan = planGuestKeyboardEvents(params);
  if (plan === null) throw new GuestInputRefusedError("This key cannot be sent to a tab that is not focused. Send text with Input.insertText. Nothing was sent.");
  if (typeof wc.sendInputEvent !== "function") return false;
  admit?.();
  for (const event of plan.events) {
    wc.sendInputEvent(event);
  }
  for (const command of plan.commands) {
    if (command === "selectAll" && typeof wc.selectAll === "function") wc.selectAll();
    else if (command === "undo" && typeof wc.undo === "function") wc.undo();
    else if (command === "redo" && typeof wc.redo === "function") wc.redo();
    else if (command === "deleteBackward" && typeof wc.delete === "function") wc.delete();
  }
  // Wait one page task turn so key handlers and form submit handlers run before the caller inspects state.
  await sendCdp("Runtime.evaluate", {
    expression: SETTLE_MESSAGE_CHANNEL,
    awaitPromise: true,
  }).catch(() => undefined);
  return true;
}

const MAX_SHADOW_DESCENT_DEPTH = 32;
const MAX_SHADOW_ASCENT_HOPS = 512;

function buildDeepElementHitSnippet(x: number, y: number): string {
  return `
    let doc = document;
    let curX = ${x}, curY = ${y};
    let el = typeof document.elementFromPoint === "function" ? document.elementFromPoint(${x}, ${y}) : null;
    for (let depth = 0; el && depth < ${MAX_SHADOW_DESCENT_DEPTH}; depth += 1) {
      if (el.shadowRoot && typeof el.shadowRoot.elementFromPoint === "function") {
        const inner = el.shadowRoot.elementFromPoint(curX, curY);
        if (!inner || inner === el) break;
        el = inner;
        continue;
      }
      if (el.tagName === "IFRAME" && el.contentDocument && typeof el.contentDocument.elementFromPoint === "function") {
        const rect = typeof el.getBoundingClientRect === "function" ? el.getBoundingClientRect() : null;
        if (!rect) break;
        const nextX = curX - rect.left, nextY = curY - rect.top;
        const inner = el.contentDocument.elementFromPoint(nextX, nextY);
        if (!inner) break;
        doc = el.contentDocument;
        curX = nextX;
        curY = nextY;
        el = inner;
        continue;
      }
      break;
    }
    const win = doc.defaultView || window;
    const styleOf = (node) => (typeof win.getComputedStyle === "function" ? win.getComputedStyle(node) : getComputedStyle(node));
    const nextParent = (node) =>
      node.assignedSlot ??
      node.parentElement ??
      (node.parentNode && node.parentNode.nodeType === 11 ? node.parentNode.host : null);
  `;
}

/**
 * Fallback scroll for hidden/uncomposited `<webview>` guests when CDP `mouseWheel` stalls or moves 0px (BD-215).
 * Targets the nearest scrollable container under `(x, y)` (piercing open ShadowRoots & same-origin iframes) before `window.scrollBy`.
 */
export async function scrollAtPointViaCdp(
  sendCdp: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  input: { readonly x: number; readonly y: number; readonly deltaX: number; readonly deltaY: number },
): Promise<boolean> {
  const x = Math.round(input.x);
  const y = Math.round(input.y);
  const dx = Math.round(input.deltaX);
  const dy = Math.round(input.deltaY);
  const expression = `(() => {
    const dx = ${dx}, dy = ${dy};
    ${buildDeepElementHitSnippet(x, y)}
    const canScroll = (node) => {
      if (!node || node === doc.documentElement || node === doc.body || node === document.documentElement || node === document.body) return false;
      const st = styleOf(node);
      const ovY = st.overflowY, ovX = st.overflowX;
      const yOk = dy !== 0 && (ovY === "auto" || ovY === "scroll" || ovY === "overlay") && node.scrollHeight > node.clientHeight + 1;
      const xOk = dx !== 0 && (ovX === "auto" || ovX === "scroll" || ovX === "overlay") && node.scrollWidth > node.clientWidth + 1;
      return yOk || xOk;
    };
    for (let hops = 0; el && hops < ${MAX_SHADOW_ASCENT_HOPS}; hops += 1) {
      if (canScroll(el)) {
        const beforeTop = el.scrollTop, beforeLeft = el.scrollLeft;
        el.scrollBy({ left: dx, top: dy, behavior: "instant" });
        if (el.scrollTop !== beforeTop || el.scrollLeft !== beforeLeft) return true;
      }
      el = nextParent(el);
    }
    if (win !== window) {
      const beforeWinY = win.scrollY, beforeWinX = win.scrollX;
      win.scrollBy({ left: dx, top: dy, behavior: "instant" });
      if (win.scrollY !== beforeWinY || win.scrollX !== beforeWinX) return true;
    }
    const beforeY = window.scrollY, beforeX = window.scrollX;
    window.scrollBy({ left: dx, top: dy, behavior: "instant" });
    return window.scrollY !== beforeY || window.scrollX !== beforeX;
  })()`;
  const reply = (await sendCdp("Runtime.evaluate", {
    expression,
    returnByValue: true,
  })) as { readonly result?: { readonly value?: unknown } } | null;
  return reply?.result?.value === true;
}

const SCROLL_PROBE_WORLD_NAME = "goat2-scroll-probe";
const SCROLL_PROBE_TIMEOUT_MS = 200;

/**
 * Scroll offsets of the nearest scrollable container under `(x, y)` (the one `scrollAtPointViaCdp` would scroll,
 * piercing open ShadowRoots and same-origin iframes), or `{ left: 0, top: 0 }` when only the window scrolls there.
 * Lets a wheel scroll be judged by what actually moved, including inner containers such as Shadow DOM panels and
 * virtualized tables. Only two finite numbers come back.
 */
export async function scrollOffsetsAtPointViaCdp(
  sendCdp: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  input: { readonly x: number; readonly y: number },
): Promise<{ readonly left: number; readonly top: number } | null> {
  const x = Math.round(input.x);
  const y = Math.round(input.y);
  // An isolated world shares the DOM but none of the page's JavaScript, so getters or methods the page redefined
  // never run here; the evaluate timeout bounds a page that blocks its main thread.
  const tree = (await sendCdp("Page.getFrameTree", {})) as { readonly frameTree?: { readonly frame?: { readonly id?: unknown } } } | null;
  const frameId = tree?.frameTree?.frame?.id;
  if (typeof frameId !== "string" || frameId.length === 0) return null;
  const world = (await sendCdp("Page.createIsolatedWorld", { frameId, worldName: SCROLL_PROBE_WORLD_NAME })) as {
    readonly executionContextId?: unknown;
  } | null;
  if (typeof world?.executionContextId !== "number") return null;
  const expression = `(() => {
    ${buildDeepElementHitSnippet(x, y)}
    const scrollable = (node) => {
      if (!node || node === doc.documentElement || node === doc.body || node === document.documentElement || node === document.body) return false;
      const st = styleOf(node);
      const ok = (v) => v === "auto" || v === "scroll" || v === "overlay";
      return (ok(st.overflowY) && node.scrollHeight > node.clientHeight + 1) || (ok(st.overflowX) && node.scrollWidth > node.clientWidth + 1);
    };
    let found = null;
    for (let hops = 0; el && hops < ${MAX_SHADOW_ASCENT_HOPS}; hops += 1) {
      if (scrollable(el)) {
        found = el;
        break;
      }
      el = nextParent(el);
    }
    return found ? [Number(found.scrollLeft), Number(found.scrollTop)] : [0, 0];
  })()`;
  const reply = (await sendCdp("Runtime.evaluate", {
    contextId: world.executionContextId,
    expression,
    returnByValue: true,
    awaitPromise: false,
    silent: true,
    timeout: SCROLL_PROBE_TIMEOUT_MS,
  })) as { readonly exceptionDetails?: unknown; readonly result?: { readonly value?: unknown } } | null;
  if (reply?.exceptionDetails) return null;
  const value = reply?.result?.value;
  if (!Array.isArray(value) || value.length !== 2) return null;
  const [left, top] = value as [unknown, unknown];
  if (typeof left !== "number" || typeof top !== "number" || !Number.isFinite(left) || !Number.isFinite(top)) return null;
  return { left, top };
}
