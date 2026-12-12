/**
 * Pure policies shared with the native feed: WebView navigation, the WebView pool and the pinned tail.
 * Swift and Kotlin implement the same rules against `tests/fixtures/policies.json`.
 */
import type { KeyboardLiftMode } from "./contract.ts";

const withoutFragment = (url: string): string => url.split("#", 1)[0] ?? "";

/** An html render may load only its own host URL (fragment ignored), as `HtmlRenderWebView` does. */
export function htmlRenderAllowsNavigation(url: string, uri: string): boolean {
  return url.length > 0 && withoutFragment(url) === withoutFragment(uri);
}

const HTTPS_FRAME_DOMAIN_PATTERN = /^https:\/\/(\*\.)?([a-z0-9-]+(?:\.[a-z0-9-]+)*)(?::(\d{1,5}))?$/i;

function hasControlChar(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

function parseHttpUrl(raw: string): URL | null {
  if (raw.length === 0 || hasControlChar(raw)) return null;
  try {
    const parsed = new URL(raw);
    return (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      parsed.hostname.length > 0 &&
      parsed.username === "" &&
      parsed.password === ""
      ? parsed
      : null;
  } catch {
    return null;
  }
}

function matchesHttpsFrameDomain(target: URL, frameDomains: ReadonlyArray<string>): boolean {
  if (target.protocol !== "https:" || frameDomains.length === 0) return false;
  const targetHost = target.hostname.toLowerCase();
  const targetPort = target.port || "443";
  for (const domain of frameDomains) {
    const match = HTTPS_FRAME_DOMAIN_PATTERN.exec(domain);
    if (!match) continue;
    const wildcard = match[1] !== undefined;
    const host = match[2]!.toLowerCase();
    const port = match[3] ?? "443";
    if (targetPort !== port) continue;
    if (wildcard ? targetHost.endsWith("." + host) : targetHost === host) return true;
  }
  return false;
}

/** Same rule as `shouldAllowMcpAppNavigation` in the current MCP app WebView. */
export function mcpAppAllowsNavigation(
  request: { readonly url: string; readonly isTopFrame?: boolean | undefined },
  appUri: string,
  frameDomains: ReadonlyArray<string>,
  platform: string,
): boolean {
  if (typeof request.url !== "string" || request.url.length === 0) return false;
  if (withoutFragment(request.url) === "about:blank") return true;
  const initial = parseHttpUrl(appUri);
  const target = parseHttpUrl(request.url);
  if (initial === null || target === null) return false;
  if (withoutFragment(target.href) === withoutFragment(initial.href)) return true;
  return (
    (request.isTopFrame === false || platform === "android") && matchesHttpsFrameDomain(target, frameDomains)
  );
}

export type WebViewPressure = "normal" | "memoryWarning" | "background";

export const WEBVIEW_CAPS: Readonly<Record<WebViewPressure, number>> = {
  normal: 2,
  memoryWarning: 1,
  background: 0,
};

/** Live WebViews, most recently used first. Evicted rows show a restore control. */
export class WebViewLru {
  #live: string[] = [];
  #pressure: WebViewPressure = "normal";

  live(): ReadonlyArray<string> {
    return [...this.#live];
  }

  touch(id: string): { readonly granted: boolean; readonly evicted: ReadonlyArray<string> } {
    const cap = WEBVIEW_CAPS[this.#pressure];
    if (cap === 0) return { granted: false, evicted: [] };
    this.#live = [id, ...this.#live.filter((live) => live !== id)];
    return { granted: true, evicted: this.#trim(cap) };
  }

  setPressure(pressure: WebViewPressure): ReadonlyArray<string> {
    this.#pressure = pressure;
    return this.#trim(WEBVIEW_CAPS[pressure]);
  }

  remove(id: string): void {
    this.#live = this.#live.filter((live) => live !== id);
  }

  /** Drops the least recently used entries past `cap`, least recent first. */
  #trim(cap: number): ReadonlyArray<string> {
    const evicted: string[] = [];
    while (this.#live.length > cap) evicted.push(this.#live.pop()!);
    return evicted;
  }
}

export interface ScrollPositionEvent {
  readonly pinned: boolean;
  readonly nearBottom: boolean;
}

/**
 * Keeps the newest row visible while the user stays at the bottom. Only a user scroll (drag or
 * deceleration) changes the pin; programmatic moves and self-sizing never do.
 */
export class PinnedTailAnchor {
  pinned = true;
  nearBottom = true;
  #liftMode: KeyboardLiftMode = "whenAtEnd";
  #emitted: ScrollPositionEvent = { pinned: true, nearBottom: true };

  constructor(readonly threshold: number = 24) {}

  setLiftMode(mode: KeyboardLiftMode): void {
    this.#liftMode = mode;
  }

  /** The offset to scroll to after content changed size, or null to leave the user where they are. */
  contentChanged(contentHeight: number, viewport: number): number | null {
    return this.pinned ? Math.max(0, contentHeight - viewport) : null;
  }

  scrolled(offset: number, contentHeight: number, viewport: number, user: boolean): ScrollPositionEvent | null {
    const distance = Math.max(0, contentHeight - (offset + viewport));
    this.nearBottom = distance <= this.threshold;
    if (user) this.pinned = this.nearBottom;
    return this.#emit();
  }

  /** The keyboard or composer changed the visible height. */
  insetChanged(contentHeight: number, viewport: number): { readonly target: number | null; readonly emit: ScrollPositionEvent | null } {
    if (this.#liftMode === "persistent") this.pinned = true;
    if (!this.pinned) return { target: null, emit: this.#emit() };
    this.nearBottom = true;
    return { target: Math.max(0, contentHeight - viewport), emit: this.#emit() };
  }

  /** A send (or another explicit "go to the end"): pin again and scroll to the tail. */
  repin(contentHeight: number, viewport: number): { readonly target: number; readonly emit: ScrollPositionEvent | null } {
    this.pinned = true;
    this.nearBottom = true;
    return { target: Math.max(0, contentHeight - viewport), emit: this.#emit() };
  }

  /** A jump to a row: stop following the tail until the user returns to it or the caller re-pins. */
  unpin(): ScrollPositionEvent | null {
    this.pinned = false;
    return this.#emit();
  }

  #emit(): ScrollPositionEvent | null {
    if (this.#emitted.pinned === this.pinned && this.#emitted.nearBottom === this.nearBottom) return null;
    this.#emitted = { pinned: this.pinned, nearBottom: this.nearBottom };
    return this.#emitted;
  }
}
