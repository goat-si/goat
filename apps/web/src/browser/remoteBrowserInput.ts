// Pure coordinate mapping and input translation helpers for interactive remote & hosted browser live views.
// Kept zero-React so coordinate math, object-contain letterboxing, forbidden host shortcut guards, and
// pointer-move throttling have fast deterministic unit tests.
import type { LiveViewInputEvent, LiveViewMouseButton } from "@goat2/contracts-rs";
import { isImeComposingEvent, type ImeKeyEventLike } from "../ui-state/ime.ts";
import "../i18n/groups/surfaceView.ts";
import { webT } from "../i18n/index.ts";

export const MAX_LIVE_COORD = 16_384;
export const MAX_LIVE_CLICK_COUNT = 10;
export const MAX_LIVE_WHEEL_DELTA = 32_768;
export const LIVE_POINTER_MOVE_INTERVAL_MS = 40;
export const LIVE_INPUT_MAX_TEXT_CHARS = 10_000;

export interface ContainedImageRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface ElementBoxRect {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

export interface LiveViewportPoint {
  readonly x: number;
  readonly y: number;
}

/**
 * Computes the rendered image rectangle inside a `(containerWidth, containerHeight)` box
 * drawn with CSS `object-contain` for media of aspect `(mediaWidth, mediaHeight)`.
 */
export function containImageRect(
  containerWidth: number,
  containerHeight: number,
  mediaWidth: number,
  mediaHeight: number,
): ContainedImageRect | null {
  if (
    !Number.isFinite(containerWidth) ||
    !Number.isFinite(containerHeight) ||
    containerWidth <= 0 ||
    containerHeight <= 0
  ) {
    return null;
  }
  if (
    !Number.isFinite(mediaWidth) ||
    !Number.isFinite(mediaHeight) ||
    mediaWidth <= 0 ||
    mediaHeight <= 0
  ) {
    return { x: 0, y: 0, width: containerWidth, height: containerHeight };
  }
  const containerAspect = containerWidth / containerHeight;
  const mediaAspect = mediaWidth / mediaHeight;
  if (mediaAspect > containerAspect) {
    const renderedHeight = containerWidth / mediaAspect;
    return {
      x: 0,
      y: (containerHeight - renderedHeight) / 2,
      width: containerWidth,
      height: renderedHeight,
    };
  }
  const renderedWidth = containerHeight * mediaAspect;
  return {
    x: (containerWidth - renderedWidth) / 2,
    y: 0,
    width: renderedWidth,
    height: containerHeight,
  };
}

/**
 * Maps a DOM client point `(clientX, clientY)` over an `object-contain` `<img>` element into host
 * CSS viewport coordinates `(0..=viewportWidth, 0..=viewportHeight)` clamped to wire bounds.
 *
 * When `clampToImage` is `false` (default for `pointerdown` and `wheel`), returns `null` if the
 * pointer lies inside letterbox/pillarbox margins so empty margins never trigger stray page clicks.
 * When `clampToImage` is `true` (active pointer drag / `pointerup`), clamps cleanly to the edges.
 */
export function mapClientPointToLiveViewport(
  box: ElementBoxRect,
  clientX: number,
  clientY: number,
  frameWidth: number,
  frameHeight: number,
  viewportWidth: number,
  viewportHeight: number,
  options: { readonly clampToImage?: boolean } = {},
): LiveViewportPoint | null {
  if (
    !Number.isFinite(clientX) ||
    !Number.isFinite(clientY) ||
    !Number.isFinite(viewportWidth) ||
    !Number.isFinite(viewportHeight) ||
    viewportWidth <= 0 ||
    viewportHeight <= 0
  ) {
    return null;
  }
  const mediaWidth = Number.isFinite(frameWidth) && frameWidth > 0 ? frameWidth : viewportWidth;
  const mediaHeight = Number.isFinite(frameHeight) && frameHeight > 0 ? frameHeight : viewportHeight;
  const rendered = containImageRect(box.width, box.height, mediaWidth, mediaHeight);
  if (!rendered || rendered.width <= 0 || rendered.height <= 0) return null;

  const localX = clientX - box.left;
  const localY = clientY - box.top;
  const inBounds =
    localX >= rendered.x &&
    localX <= rendered.x + rendered.width &&
    localY >= rendered.y &&
    localY <= rendered.y + rendered.height;
  if (!inBounds && options.clampToImage !== true) return null;

  const fx = Math.min(1, Math.max(0, (localX - rendered.x) / rendered.width));
  const fy = Math.min(1, Math.max(0, (localY - rendered.y) / rendered.height));
  return {
    x: Math.min(MAX_LIVE_COORD, Math.max(0, Math.round(fx * viewportWidth))),
    y: Math.min(MAX_LIVE_COORD, Math.max(0, Math.round(fy * viewportHeight))),
  };
}

/** Converts DOM `PointerEvent.button` index into wire `LiveViewMouseButton`. */
export function mouseButtonFromPointer(button: number): LiveViewMouseButton {
  if (button === 1) return "middle";
  if (button === 2) return "right";
  if (button === 0) return "left";
  return "none";
}

/** Modifier bitmask matching wire contract & GOAT 1 (`Alt=1, Ctrl=2, Meta=4, Shift=8`). */
export function liveModifiersBitmask(event: {
  readonly altKey: boolean;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly shiftKey: boolean;
}): number {
  return (
    (event.altKey ? 1 : 0) |
    (event.ctrlKey ? 2 : 0) |
    (event.metaKey ? 4 : 0) |
    (event.shiftKey ? 8 : 0)
  );
}

/** Clamps wheel delta to wire `LiveViewInputEvent::Wheel` range `[-32768, 32768]`. */
export function clampLiveWheelDelta(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(-MAX_LIVE_WHEEL_DELTA, Math.min(MAX_LIVE_WHEEL_DELTA, Math.round(value)));
}

/**
 * Mirrors host `is_forbidden_live_key` (`live_control.rs`) so host/window/DevTools shortcuts
 * (F12, Alt+F4, Cmd+Q/W/N/H/M/,, Cmd/Ctrl+Shift/Alt+I/J/C) are neither sent nor swallowed.
 */
export function isForbiddenRemoteLiveKey(
  key: string,
  code: string,
  keyCode: number | undefined,
  modifiers: number,
): boolean {
  const lower = key.toLowerCase();
  const normCode = code.toLowerCase();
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

/** True when a keydown/keyup represents the native clipboard paste chord (Cmd/Ctrl+V). */
export function isLivePasteShortcut(event: {
  readonly key: string;
  readonly code: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
}): boolean {
  if (event.altKey || event.shiftKey) return false;
  if (!event.metaKey && !event.ctrlKey) return false;
  return event.key.toLowerCase() === "v" || event.code.toLowerCase() === "keyv";
}

export interface KeyEventLike {
  readonly key: string;
  readonly code: string;
  readonly keyCode?: number;
  readonly isComposing?: boolean;
  readonly altKey: boolean;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly shiftKey: boolean;
}

/**
 * Builds a wire `LiveViewInputEvent` (`type: "key"`) or returns `null` when the browser event
 * should NOT be intercepted (IME composition, forbidden host shortcut, or native paste chord).
 */
export function buildLiveKeyInputEvent(
  action: "down" | "up",
  event: KeyEventLike,
): Extract<LiveViewInputEvent, { type: "key" }> | null {
  if (event.isComposing || event.keyCode === 229 || event.key === "Process" || event.key === "Dead" || event.key.length === 0) {
    return null;
  }
  const modifiers = liveModifiersBitmask(event);
  const keyCode =
    typeof event.keyCode === "number" && Number.isSafeInteger(event.keyCode) && event.keyCode > 0 && event.keyCode <= 65_535
      ? event.keyCode
      : undefined;
  if (isForbiddenRemoteLiveKey(event.key, event.code, keyCode, modifiers)) return null;
  if (isLivePasteShortcut(event)) return null;
  // Cmd+A / Ctrl+C are editing shortcuts and carry no `text`; Option (Alt) and AltGr (Ctrl+Alt) characters are typed.
  const isPlainPrintable = liveKeyTypesText(action, event);
  return {
    type: "key",
    action,
    key: event.key.slice(0, 64),
    code: event.code.slice(0, 64),
    ...(keyCode !== undefined ? { keyCode } : {}),
    ...(isPlainPrintable ? { text: event.key } : {}),
    modifiers,
  };
}

/** Whether a key press types its `key` as text: no Cmd, and no Ctrl unless Alt is held too (AltGr on Windows/Linux). */
export function liveKeyTypesText(
  action: "down" | "up",
  event: Pick<KeyEventLike, "key" | "metaKey" | "ctrlKey" | "altKey">,
): boolean {
  return action === "down" && event.key.length === 1 && !event.metaKey && (!event.ctrlKey || event.altKey);
}

const DISALLOWED_TEXT_CONTROLS = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/gu;

/** Sanitizes pasted or IME-committed text for `LiveViewInputEvent::Text` (returns null if empty). */
export function sanitizeLiveInputText(raw: string): string | null {
  const cleaned = raw.replace(DISALLOWED_TEXT_CONTROLS, "");
  if (cleaned.length === 0) return null;
  // Slice by Unicode scalar value so surrogate pairs are never split.
  const parts: string[] = [];
  let count = 0;
  for (const ch of cleaned) {
    if (count >= LIVE_INPUT_MAX_TEXT_CHARS) break;
    parts.push(ch);
    count += 1;
  }
  return parts.length > 0 ? parts.join("") : null;
}

/** Same window as the IME-safe forms' commit Enter (`IME_COMMIT_ENTER_WINDOW_MS` in ui-state/imeForm.ts). */
export const LIVE_IME_POST_COMMIT_WINDOW_MS = 40;

/**
 * Composition state of one live view's IME sink. Mutated only by the functions below, from event handlers, so the
 * component holding it needs no effect. Timestamps are the events' own `timeStamp`s.
 */
export interface LiveImeGuard {
  composing: boolean;
  lastCommitAt: number;
  lastCommitText: string;
  lastEndedWasCancel: boolean;
  /** The key whose keydown the IME took (while composing, or the Enter/Escape that ended it), so its keyup is taken too. */
  suppressedOrderBKey: string | null;
  /** Escape was pressed during the current composition: it ends as a cancel whatever the sink still holds. */
  escapeInComposition: boolean;
}

export function createLiveImeGuard(): LiveImeGuard {
  return {
    composing: false,
    lastCommitAt: Number.NEGATIVE_INFINITY,
    lastCommitText: "",
    lastEndedWasCancel: false,
    suppressedOrderBKey: null,
    escapeInComposition: false,
  };
}

/** Forgets every composition: on blur, on losing or taking control, and when the sink unmounts. */
export function resetLiveImeGuard(guard: LiveImeGuard): void {
  guard.composing = false;
  guard.lastCommitAt = Number.NEGATIVE_INFINITY;
  guard.lastCommitText = "";
  guard.lastEndedWasCancel = false;
  guard.suppressedOrderBKey = null;
  guard.escapeInComposition = false;
}

export function beginLiveImeComposition(guard: LiveImeGuard): void {
  guard.composing = true;
  guard.escapeInComposition = false;
}

/**
 * Ends a composition and returns the text to send, or null. A non-empty string `data` commits. Without one, the
 * sink's `fallbackValue` commits (input methods such as IBus and Fcitx, and a commit forced by blur, leave `data`
 * empty), unless Escape ended the composition. The sink is cleared after every commit, so the value only ever holds
 * the current composition and nothing already sent comes back. Otherwise it is a cancel: nothing is sent.
 */
export function endLiveImeComposition(guard: LiveImeGuard, data: unknown, now: number, fallbackValue = ""): string | null {
  const escaped = guard.escapeInComposition;
  guard.composing = false;
  guard.escapeInComposition = false;
  guard.lastCommitAt = now;
  const raw = typeof data === "string" && data !== "" ? data : escaped ? "" : fallbackValue;
  const text = raw === "" ? null : sanitizeLiveInputText(raw);
  if (text === null) {
    guard.lastEndedWasCancel = true;
    guard.lastCommitText = "";
    return null;
  }
  guard.lastEndedWasCancel = false;
  guard.lastCommitText = text;
  return text;
}

export type LiveImeKeyEvent = Pick<KeyEventLike, "key" | "code"> & ImeKeyEventLike;

/**
 * Whether a keydown/keyup belongs to the IME and must not reach the page. Every key while composing (`isComposing`,
 * keyCode 229, "Process", "Dead"). Also the Enter that confirmed a composition, and the Enter or Escape that cancelled
 * one, when the browser sends it after `compositionend` with `isComposing` false (macOS Chromium and Safari): its
 * keydown within the commit window. The keyup of any key whose keydown was taken is taken too, also when it arrives after the
 * composition ended, so the page never sees an orphan keyup.
 */
export function suppressLiveImeKey(
  guard: LiveImeGuard,
  action: "down" | "up",
  event: LiveImeKeyEvent,
  now: number,
): boolean {
  const pairKey = event.code || event.key;
  if (guard.composing || isImeComposingEvent(event) || event.key === "Process" || event.key === "Dead") {
    if (action === "down") {
      guard.suppressedOrderBKey = pairKey;
      if (guard.composing && (event.key === "Escape" || event.code === "Escape")) guard.escapeInComposition = true;
    } else if (guard.suppressedOrderBKey === pairKey) guard.suppressedOrderBKey = null;
    return true;
  }
  if (action === "up") {
    if (guard.suppressedOrderBKey === null || guard.suppressedOrderBKey !== pairKey) return false;
    guard.suppressedOrderBKey = null;
    return true;
  }
  const withinCommit = now - guard.lastCommitAt <= LIVE_IME_POST_COMMIT_WINDOW_MS;
  const endsComposition = event.key === "Enter" || (event.key === "Escape" && guard.lastEndedWasCancel);
  if (withinCommit && endsComposition) {
    guard.suppressedOrderBKey = pairKey;
    guard.lastCommitAt = Number.NEGATIVE_INFINITY;
    return true;
  }
  if (guard.suppressedOrderBKey === pairKey) guard.suppressedOrderBKey = null;
  return false;
}

export interface LiveImeInputLike {
  readonly isComposing?: boolean | undefined;
  readonly inputType?: string | undefined;
}

/**
 * Whether an `input` event on the sink is the IME's own: anything during a composition or carrying a composition
 * input type, and the duplicate `insertText` echo of the text a composition just committed. A space or letter typed
 * after a Hangul syllable is a different value and passes through.
 */
export function ignoreLiveImeInput(guard: LiveImeGuard, input: LiveImeInputLike, value: string, now: number): boolean {
  if (guard.composing || input.isComposing === true) return true;
  const type = input.inputType;
  if (type === "insertCompositionText" || type === "deleteCompositionText" || type === "insertFromComposition") return true;
  return (
    type === "insertText" &&
    guard.lastCommitText !== "" &&
    value === guard.lastCommitText &&
    now - guard.lastCommitAt <= LIVE_IME_POST_COMMIT_WINDOW_MS
  );
}

/**
 * Throttles high-frequency `pointermove` bursts so 60–120 Hz mouse movement never overflows
 * the host's 64-slot `LiveViewControlQueue`.
 */
export function shouldSendLivePointerMove(
  lastSentAtMs: number,
  nowMs: number,
  intervalMs: number = LIVE_POINTER_MOVE_INTERVAL_MS,
): boolean {
  return nowMs - lastSentAtMs >= intervalMs;
}

/** Extracts a concise display label (hostname or "localhost") for a submitted http(s) URL. */
export function siteLabelForUrl(rawUrl: string): string | undefined {
  try {
    const parsed = new URL(rawUrl);
    const host = parsed.hostname.replace(/^www\./i, "");
    if (!host) return undefined;
    if (host === "localhost" || host === "127.0.0.1" || host === "::1") return "localhost";
    return host;
  } catch {
    return undefined;
  }
}

const URL_SCHEME_WITH_AUTHORITY_RE = /^[a-z][a-z\d+.-]*:\/\//i;
const URL_SCHEME_PREFIX_RE = /^([a-z][a-z\d+.-]*):/i;
const BARE_HOST_PORT_RE = /^[^/?#:@]+:\d+(?:[/?#]|$)/;
const LOOPBACK_HOST_RE = /^(?:localhost|[^/?#:@]+\.localhost|127(?:\.\d{1,3}){3}|\[::1\])$/i;
const ADDRESS_HOST_RE = /^(?:localhost|\d{1,3}(?:\.\d{1,3}){3}|\[[\da-f:.]+\])$/i;
const NON_WEB_SCHEMES = new Set([
  "about:",
  "blob:",
  "chrome:",
  "data:",
  "file:",
  "ftp:",
  "javascript:",
  "mailto:",
  "sms:",
  "ssh:",
  "tel:",
  "view-source:",
  "ws:",
  "wss:",
]);

/**
 * Pure address-bar normalizer matching GOAT's preview URL rules without importing `@goat2/shared`:
 * accepts `http://` / `https://`, bare domains and `host:port` (defaulting loopback to `http://`
 * and everything else to `https://`), rejects non-web schemes (`javascript:`, `file:`, `data:`,
 * `ftp:`, etc.), and turns plain search queries into the configured search template URL.
 */
export function resolveRemoteBrowserAddressInput(
  rawInput: string,
  searchUrlTemplate = "https://duckduckgo.com/?q=%s",
): { readonly ok: true; readonly url: string } | { readonly ok: false } {
  const trimmed = rawInput.trim();
  if (!trimmed) return { ok: false };
  const parseHttpUrl = (candidate: string): string | null => {
    try {
      const parsed = new URL(candidate);
      if ((parsed.protocol === "http:" || parsed.protocol === "https:") && parsed.hostname) {
        return parsed.toString();
      }
    } catch {
      // Invalid URL syntax.
    }
    return null;
  };
  if (URL_SCHEME_WITH_AUTHORITY_RE.test(trimmed)) {
    const url = parseHttpUrl(trimmed);
    return url ? { ok: true, url } : { ok: false };
  }
  if (!/\s/.test(trimmed)) {
    const schemeMatch = URL_SCHEME_PREFIX_RE.exec(trimmed);
    const schemeName = schemeMatch?.[1];
    const protocol = schemeName ? `${schemeName.toLowerCase()}:` : undefined;
    if (protocol && (NON_WEB_SCHEMES.has(protocol) || !BARE_HOST_PORT_RE.test(trimmed))) {
      if (protocol !== "http:" && protocol !== "https:") return { ok: false };
      const url = parseHttpUrl(trimmed);
      return url ? { ok: true, url } : { ok: false };
    }
    const authority = trimmed.split(/[/?#]/, 1)[0] ?? "";
    const hostPort = authority.replace(/^[^@]*@/, "");
    const host = hostPort.replace(/:\d+$/, "");
    const hasPort = host.length < hostPort.length;
    if (hasPort || ADDRESS_HOST_RE.test(host) || /^[^.]+(?:\.[^.]+)+\.?$/.test(host)) {
      const scheme = LOOPBACK_HOST_RE.test(host) ? "http://" : "https://";
      const url = parseHttpUrl(`${scheme}${trimmed}`);
      if (url) return { ok: true, url };
    }
  }
  const searchUrl = parseHttpUrl(searchUrlTemplate.replaceAll("%s", encodeURIComponent(trimmed)));
  return searchUrl ? { ok: true, url: searchUrl } : { ok: false };
}

export type RemoteBrowserNoPictureState =
  | "connecting"
  | "offline"
  | "relay-off"
  | "waiting"
  | "closed"
  | "private"
  | "paused"
  | "stopped"
  | "unsupported"
  | "capture-failed";

export function remoteBrowserNoPictureState(reason: string): RemoteBrowserNoPictureState {
  switch (reason) {
    case "unsupported":
      return "unsupported";
    case "windowUnknown":
      return "waiting";
    case "windowGone":
      return "closed";
    case "private":
      return "private";
    case "paused":
      return "paused";
    case "stopped":
      return "stopped";
    default:
      return "capture-failed";
  }
}

export function remoteBrowserErrorMessage(result: unknown, fallback: string): string {
  if (result instanceof Error && result.message.trim().length > 0) return result.message.trim();
  if (result && typeof result === "object" && "error" in result) {
    const err = (result as { error?: { message?: string; reason?: string; code?: string } }).error;
    if (err?.reason === "bad_frame") {
      return webT("surfaceView.updateHostForTabs");
    }
    const text = err?.message?.trim() || err?.reason?.trim() || err?.code?.trim();
    if (text) return text;
  }
  return fallback;
}
