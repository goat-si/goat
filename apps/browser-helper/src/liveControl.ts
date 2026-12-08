// Paired-person interactive browser takeover & input for headless browser-helper tabs.
//
// Ported from GOAT 1:
// - `apps/server/src/preview/ServerBrowserViewerInput.ts:10-49,106-124` (EDITABLE_AT_POINT_SCRIPT,
//   editingCommand, releaseViewerInput)
// - `apps/server/src/preview/ServerBrowserClipboard.ts:107-133` (dispatchViewerKey)
// - `apps/server/src/preview/ServerBrowser.ts:2169-2280` (dispatchViewerInput)
//
// Invoked ONLY by host `ScreenTabRequest::Human*` ops (structurally unreachable from MCP/agents).
import type { ScreenTabOutcome } from "./observation.ts";
import type { PageLike } from "./pageAdapter.ts";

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

const MAX_TEXT_CHARS = 10_000;

export type HelperLiveInputEvent =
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

interface TakeoverState {
  active: boolean;
  readonly pressedKeys: Map<string, { readonly key: string; readonly code: string }>;
  readonly pressedButtons: Map<"left" | "middle" | "right", { readonly x: number; readonly y: number }>;
  closeHooked: boolean;
}

const takeoverByPage = new WeakMap<PageLike, TakeoverState>();

function stateFor(page: PageLike): TakeoverState {
  let entry = takeoverByPage.get(page);
  if (!entry) {
    entry = { active: false, pressedKeys: new Map(), pressedButtons: new Map(), closeHooked: false };
    takeoverByPage.set(page, entry);
  }
  if (!entry.closeHooked) {
    entry.closeHooked = true;
    page.onClose(() => {
      entry.active = false;
      entry.pressedKeys.clear();
      entry.pressedButtons.clear();
    });
  }
  return entry;
}

export function isHumanTakeoverActive(page: PageLike): boolean {
  return takeoverByPage.get(page)?.active === true;
}

const LIVE_FRAME_MIN_WIDTH = 16;
const LIVE_FRAME_MAX_WIDTH = 960;
const LIVE_FRAME_DEFAULT_QUALITY = 70;
const LIVE_FRAME_MAX_BYTES = 256 * 1024;

export async function executeLiveFrameCapture(input: {
  readonly page: PageLike;
  readonly request: Readonly<Record<string, unknown>>;
  readonly timeoutMs: number;
  readonly isSecretFenced: boolean;
  readonly fitsValueBudget: (value: unknown) => boolean;
  readonly isRedactionError: (err: unknown) => boolean;
}): Promise<ScreenTabOutcome> {
  const { page, request, timeoutMs, isSecretFenced, fitsValueBudget, isRedactionError } = input;
  const maxWidth = request["maxWidth"];
  const quality = request["quality"];
  const allowHumanOwner = request["allowHumanOwner"];
  if (
    (maxWidth !== undefined && (typeof maxWidth !== "number" || !Number.isSafeInteger(maxWidth) || maxWidth < LIVE_FRAME_MIN_WIDTH || maxWidth > LIVE_FRAME_MAX_WIDTH)) ||
    (quality !== undefined && (typeof quality !== "number" || !Number.isSafeInteger(quality) || quality < 1 || quality > 100)) ||
    (allowHumanOwner !== undefined && typeof allowHumanOwner !== "boolean")
  ) {
    return { kind: "refused", reason: "params_not_allowed" };
  }
  if (typeof page.screenshotLiveFrame !== "function") return { kind: "refused", reason: "unsupported_op" };
  if (isSecretFenced) return { kind: "refused", reason: "redaction_refused" };
  try {
    const capturedAt = Date.now();
    const captured = await page.screenshotLiveFrame(timeoutMs, {
      maxWidth: typeof maxWidth === "number" ? maxWidth : LIVE_FRAME_MAX_WIDTH,
      quality: typeof quality === "number" ? quality : LIVE_FRAME_DEFAULT_QUALITY,
      maxBytes: LIVE_FRAME_MAX_BYTES,
    });
    if (captured.jpeg.byteLength < 2 || captured.jpeg[0] !== 0xff || captured.jpeg[1] !== 0xd8) {
      return { kind: "refused", reason: "unavailable" };
    }
    if (captured.jpeg.byteLength > LIVE_FRAME_MAX_BYTES) return { kind: "refused", reason: "image_too_large" };
    const vp = page.viewportSize();
    const value = {
      mimeType: "image/jpeg",
      base64: captured.jpeg.toString("base64"),
      width: captured.width,
      height: captured.height,
      viewportWidth: vp.width,
      viewportHeight: vp.height,
      capturedAt,
    };
    return fitsValueBudget(value) ? { kind: "ok", value } : { kind: "refused", reason: "image_too_large" };
  } catch (err) {
    if (isRedactionError(err)) {
      const sub = (err as { readonly subreason?: string }).subreason;
      return { kind: "refused", reason: sub === "top-frame-navigated" || sub === "subframe-navigated" ? "transient_frame_navigation" : "redaction_refused" };
    }
    return { kind: "refused", reason: "unavailable" };
  }
}

/** Editing command mapping (GOAT 1 `ServerBrowserViewerInput.ts:30-49`). */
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

/** Rejects dangerous host/window/DevTools shortcuts fail-closed across key, code, and keyCode. */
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

const DISALLOWED_CONTROL_CHAR = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/u;

function isValidLiveInputText(value: unknown): value is string {
  if (typeof value !== "string" || value.length === 0) return false;
  if (DISALLOWED_CONTROL_CHAR.test(value)) return false;
  let scalars = 0;
  for (const _ of value) {
    scalars += 1;
    if (scalars > MAX_TEXT_CHARS) return false;
  }
  return true;
}

export function parseHelperLiveInputEvent(raw: unknown): HelperLiveInputEvent | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const inRange = (v: unknown, min: number, max: number): v is number =>
    typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max;
  switch (obj["type"]) {
    case "mouse": {
      const action = obj["action"];
      const button = obj["button"];
      if (
        (action !== "move" && action !== "down" && action !== "up") ||
        (button !== "none" && button !== "left" && button !== "middle" && button !== "right") ||
        !inRange(obj["x"], 0, 16_384) ||
        !inRange(obj["y"], 0, 16_384) ||
        !inRange(obj["buttons"], 0, 7) ||
        !inRange(obj["clickCount"], 0, 10) ||
        !inRange(obj["modifiers"], 0, 15)
      ) {
        return null;
      }
      return {
        type: "mouse",
        action,
        x: obj["x"],
        y: obj["y"],
        button,
        buttons: obj["buttons"],
        clickCount: obj["clickCount"],
        modifiers: obj["modifiers"],
      };
    }
    case "wheel":
      if (
        !inRange(obj["x"], 0, 16_384) ||
        !inRange(obj["y"], 0, 16_384) ||
        !inRange(obj["deltaX"], -32_768, 32_768) ||
        !inRange(obj["deltaY"], -32_768, 32_768) ||
        !inRange(obj["modifiers"], 0, 15)
      ) {
        return null;
      }
      return {
        type: "wheel",
        x: obj["x"],
        y: obj["y"],
        deltaX: obj["deltaX"],
        deltaY: obj["deltaY"],
        modifiers: obj["modifiers"],
      };
    case "key": {
      const action = obj["action"];
      const key = obj["key"];
      const code = obj["code"];
      const keyCode = obj["keyCode"];
      const text = obj["text"];
      if (
        (action !== "down" && action !== "up") ||
        typeof key !== "string" ||
        key.length === 0 ||
        key.length > 64 ||
        typeof code !== "string" ||
        code.length > 64 ||
        (keyCode !== undefined && !inRange(keyCode, 0, 65_535)) ||
        (text !== undefined && !isValidLiveInputText(text)) ||
        !inRange(obj["modifiers"], 0, 15)
      ) {
        return null;
      }
      return {
        type: "key",
        action,
        key,
        code,
        ...(keyCode !== undefined ? { keyCode } : {}),
        ...(text !== undefined ? { text } : {}),
        modifiers: obj["modifiers"],
      };
    }
    case "text":
      if (!isValidLiveInputText(obj["text"])) {
        return null;
      }
      return { type: "text", text: obj["text"] };
    case "probe":
      if (!inRange(obj["x"], 0, 16_384) || !inRange(obj["y"], 0, 16_384)) return null;
      return { type: "probe", x: obj["x"], y: obj["y"] };
    case "history":
      if (obj["direction"] !== "back" && obj["direction"] !== "forward") return null;
      return { type: "history", direction: obj["direction"] };
    case "reload":
      if (obj["ignoreCache"] !== undefined && typeof obj["ignoreCache"] !== "boolean") return null;
      return { type: "reload", ...(obj["ignoreCache"] !== undefined ? { ignoreCache: obj["ignoreCache"] } : {}) };
    default:
      return null;
  }
}

export function takeHumanControl(page: PageLike): ScreenTabOutcome {
  const state = stateFor(page);
  state.active = true;
  const vp = page.viewportSize();
  return { kind: "ok", value: { viewportWidth: vp.width, viewportHeight: vp.height } };
}

/** Releases all held keys/mouse buttons (port of GOAT 1 `ServerBrowserViewerInput.ts:106-124`). */
export async function releaseHumanControl(page: PageLike): Promise<ScreenTabOutcome> {
  const state = stateFor(page);
  const sendCdp = page.sendCdp?.bind(page);
  if (sendCdp) {
    for (const { key, code } of state.pressedKeys.values()) {
      await sendCdp("Input.dispatchKeyEvent", { type: "keyUp", key, code }).catch(() => undefined);
    }
    for (const [button, point] of state.pressedButtons) {
      await sendCdp("Input.dispatchMouseEvent", {
        type: "mouseReleased",
        button,
        x: point.x,
        y: point.y,
        buttons: 0,
        clickCount: 1,
      }).catch(() => undefined);
    }
  }
  state.pressedKeys.clear();
  state.pressedButtons.clear();
  state.active = false;
  const vp = page.viewportSize();
  return { kind: "ok", value: { viewportWidth: vp.width, viewportHeight: vp.height } };
}

export async function dispatchHumanInput(
  page: PageLike,
  rawEvent: unknown,
  timeoutMs: number,
): Promise<ScreenTabOutcome> {
  const state = stateFor(page);
  if (!state.active) {
    return { kind: "refused", reason: "not_in_control" };
  }
  const event = parseHelperLiveInputEvent(rawEvent);
  if (!event) {
    return { kind: "refused", reason: "params_not_allowed" };
  }
  if (event.type === "key" && isForbiddenLiveKey(event.key, event.modifiers, event.code, event.keyCode)) {
    return { kind: "refused", reason: "params_not_allowed" };
  }
  try {
    switch (event.type) {
      case "mouse": {
        if (typeof page.sendCdp !== "function") return { kind: "refused", reason: "unsupported_op" };
        const type =
          event.action === "down"
            ? "mousePressed"
            : event.action === "up"
              ? "mouseReleased"
              : "mouseMoved";
        await page.sendCdp("Input.dispatchMouseEvent", {
          type,
          x: event.x,
          y: event.y,
          button: event.button,
          buttons: event.buttons,
          clickCount: event.clickCount,
          modifiers: event.modifiers,
        });
        if (event.button !== "none") {
          if (event.action === "down") state.pressedButtons.set(event.button, { x: event.x, y: event.y });
          else if (event.action === "up") state.pressedButtons.delete(event.button);
        }
        return { kind: "ok", value: {} };
      }
      case "wheel":
        if (typeof page.sendCdp === "function") {
          await page.sendCdp("Input.dispatchMouseEvent", {
            type: "mouseWheel",
            x: event.x,
            y: event.y,
            deltaX: event.deltaX,
            deltaY: event.deltaY,
            modifiers: event.modifiers,
          });
        } else {
          await page.mouseWheel(event.x, event.y, event.deltaX, event.deltaY);
        }
        return { kind: "ok", value: {} };
      case "key": {
        if (typeof page.sendCdp !== "function") return { kind: "refused", reason: "unsupported_op" };
        if (event.action === "up") {
          await page.sendCdp("Input.dispatchKeyEvent", {
            type: "keyUp",
            key: event.key,
            code: event.code,
            modifiers: event.modifiers,
          });
          state.pressedKeys.delete(event.code || event.key);
          return { kind: "ok", value: {} };
        }
        const cmd = editingCommand(event.key, event.modifiers);
        await page.sendCdp("Input.dispatchKeyEvent", {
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
        });
        state.pressedKeys.set(event.code || event.key, { key: event.key, code: event.code });
        return { kind: "ok", value: {} };
      }
      case "text":
        if (typeof page.sendCdp === "function") {
          await page.sendCdp("Input.insertText", { text: event.text.slice(0, MAX_TEXT_CHARS) });
        } else {
          await page.insertText(event.text.slice(0, MAX_TEXT_CHARS));
        }
        return { kind: "ok", value: {} };
      case "probe": {
        if (typeof page.probeEditableAtPoint !== "function") {
          return { kind: "ok", value: { editable: false } };
        }
        const editable = await page.probeEditableAtPoint(event.x, event.y);
        return { kind: "ok", value: { editable: editable === true } };
      }
      case "history":
        if (event.direction === "back") await page.goBack(timeoutMs);
        else await page.goForward(timeoutMs);
        return { kind: "ok", value: {} };
      case "reload":
        if (event.ignoreCache === true && typeof page.sendCdp === "function") {
          await page.sendCdp("Page.reload", { ignoreCache: true });
        } else {
          await page.reload(timeoutMs);
        }
        return { kind: "ok", value: {} };
    }
  } catch {
    return { kind: "refused", reason: "unavailable" };
  }
}
