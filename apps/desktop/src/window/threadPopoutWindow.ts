// P15 thread popout windows: one thread in its own window, beside the main window. This module is the pure registry
// main uses for them (no Electron import; window/threadPopouts.ts builds the real BrowserWindow). It keeps:
// - at most MAX_THREAD_POPOUTS windows; asking for a thread that already has one focuses that window instead,
// - each popout attached to idle memory reclaim and registered with SecretCaptureGuard (without holding a hidden main
//   window unthrottled: popouts own their own host WS and outbox adoption runs over IPC),
// - the cards key the web client uses for a thread (threadOpenKey), so a notification click finds a popped-out thread.
import { GOAT_THREAD_LINK_PREFIX, type DesktopThreadDeepLink } from "../app/deepLinks.ts";
import type {
  BackgroundThrottleReason,
  BackgroundThrottlingWebContentsLike,
} from "./backgroundThrottling.ts";

export const MAX_THREAD_POPOUTS = 8;
/** The web route a popout loads (apps/web/src/popout); the thread id is one encoded path segment. */
export const THREAD_POPOUT_ROUTE = "/popout/thread/";
export const POPOUT_PATH_PREFIX = "/popout/";
export const THREAD_POPOUT_DEFAULT_SIZE = { width: 560, height: 760 } as const;
export const SURFACE_POPOUT_DEFAULT_SIZES = {
  file: { width: 920, height: 700 },
  diff: { width: 920, height: 700 },
  terminal: { width: 820, height: 560 },
} as const;
export const THREAD_POPOUT_MIN_SIZE = { width: 380, height: 440 } as const;
/** How far each further popout moves down and right of the one before, so they never open exactly on top of each other. */
export const THREAD_POPOUT_CASCADE = 28;
/** The longest cards key the main window's deep-link handler takes (apps/web useDesktopBridges.ts): dock back sends one. */
export const MAX_THREAD_OPEN_KEY_LENGTH = 256;

export type PopoutSurfaceKind = "file" | "diff" | "terminal";
export type PopoutDiffScope = "branch" | "uncommitted" | "staged" | "unstaged" | "pr" | "turn" | "thread";

export interface ThreadPopoutRef {
  readonly threadId: string;
  /** The machine (mesh node id) the thread lives on; null for a thread on this machine. */
  readonly machineId: string | null;
  /** Standalone surface kind; omitted for a full thread popout window. */
  readonly surface?: PopoutSurfaceKind;
  readonly environmentId?: string;
  readonly targetPath?: string;
  /** The line a file window opens at. */
  readonly line?: number;
  readonly terminalId?: string;
  readonly diffScope?: PopoutDiffScope;
  readonly baseRef?: string;
  readonly turnId?: string;
  readonly cwd?: string;
}
export interface ThreadPopoutBounds {
  readonly x?: number;
  readonly y?: number;
  readonly width: number;
  readonly height: number;
}
export interface ThreadPopoutRequest extends ThreadPopoutRef {
  readonly bounds?: ThreadPopoutBounds;
}
export type ThreadPopoutOpenResult =
  | { readonly ok: true; readonly focused: boolean }
  | { readonly ok: false; readonly reason: "limit"; readonly limit: number }
  | { readonly ok: false; readonly reason: "unavailable" };

interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

// A thread id or node id travels in a URL path segment or query: printable, no separators, never "." or "..".
const REF_ID = /^[^\s\u0000-\u001f\u007f/\\?#%]+$/u;
const CONTROL_CHARS = /[\u0000-\u001f\u007f]/u;
const SURFACE_KINDS: ReadonlySet<string> = new Set<PopoutSurfaceKind>(["file", "diff", "terminal"]);
const DIFF_SCOPES: ReadonlySet<string> = new Set<PopoutDiffScope>([
  "branch",
  "uncommitted",
  "staged",
  "unstaged",
  "pr",
  "turn",
  "thread",
]);
const validId = (value: unknown, max: number): value is string =>
  typeof value === "string" &&
  value.length > 0 &&
  value.length <= max &&
  value !== "." &&
  value !== ".." &&
  !value.startsWith(":remote:") &&
  REF_ID.test(value);

const validTargetPath = (value: unknown): value is string => {
  if (typeof value !== "string") return false;
  const trimmed = value.trim();
  if (
    trimmed.length === 0 ||
    trimmed !== value ||
    trimmed === "." ||
    value.length > 2048 ||
    CONTROL_CHARS.test(value) ||
    trimmed.startsWith("/") ||
    trimmed.startsWith("\\") ||
    trimmed.startsWith("~") ||
    trimmed.endsWith("/") ||
    trimmed.endsWith("\\") ||
    /^[A-Za-z]:/u.test(trimmed)
  ) {
    return false;
  }
  for (const segment of trimmed.split(/[\\/]/u)) {
    if (segment === "" || segment === ".") continue;
    if (/^[. ]+$/u.test(segment) && (segment.match(/\./gu)?.length ?? 0) >= 2) return false;
  }
  return true;
};

const validCwd = (value: unknown): value is string =>
  typeof value === "string" && value.trim().length > 0 && value.length <= 2048 && !CONTROL_CHARS.test(value);

const validBaseRef = (value: unknown): value is string =>
  typeof value === "string" && value.trim().length > 0 && value.length <= 256 && !CONTROL_CHARS.test(value) && !/\s/u.test(value);

/** A renderer's thread or standalone surface reference, or null when any field is off. */
export function parseThreadPopoutRef(raw: unknown): ThreadPopoutRef | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const record = raw as Record<string, unknown>;
  const { threadId, machineId, surface } = record;
  if (!validId(threadId, 256)) return null;
  let normalizedMachineId: string | null;
  if (machineId === undefined || machineId === null) {
    normalizedMachineId = null;
  } else {
    if (!validId(machineId, 128)) return null;
    normalizedMachineId = machineId;
  }
  // Dock back opens the thread in the main window by its cards key: a reference whose key it could not take is refused.
  const base: ThreadPopoutRef = { threadId, machineId: normalizedMachineId };
  if (threadOpenKey(base).length > MAX_THREAD_OPEN_KEY_LENGTH) return null;
  if (surface === undefined || surface === null) return base;
  if (typeof surface !== "string" || !SURFACE_KINDS.has(surface)) return null;

  const envRaw = record["environmentId"];
  let environmentId: string | undefined;
  if (envRaw !== undefined && envRaw !== null) {
    if (!validId(envRaw, 128)) return null;
    environmentId = envRaw;
  }

  if (surface === "file") {
    const targetPath = record["targetPath"];
    if (!validTargetPath(targetPath)) return null;
    const line = record["line"] ?? undefined;
    if (line !== undefined && !(typeof line === "number" && Number.isInteger(line) && line > 0 && line < 1e9)) return null;
    return {
      ...base,
      surface: "file",
      ...(environmentId !== undefined ? { environmentId } : {}),
      targetPath,
      ...(line !== undefined ? { line } : {}),
    };
  }

  if (surface === "terminal") {
    const terminalId = record["terminalId"];
    if (!validId(terminalId, 256)) return null;
    const cwdRaw = record["cwd"];
    let cwd: string | undefined;
    if (cwdRaw !== undefined && cwdRaw !== null) {
      if (!validCwd(cwdRaw)) return null;
      cwd = cwdRaw;
    }
    return {
      ...base,
      surface: "terminal",
      ...(environmentId !== undefined ? { environmentId } : {}),
      terminalId,
      ...(cwd !== undefined ? { cwd } : {}),
    };
  }

  const targetPathRaw = record["targetPath"];
  let targetPath: string | undefined;
  if (targetPathRaw !== undefined && targetPathRaw !== null) {
    if (!validTargetPath(targetPathRaw)) return null;
    targetPath = targetPathRaw;
  }
  const diffScopeRaw = record["diffScope"];
  let diffScope: PopoutDiffScope | undefined;
  if (diffScopeRaw !== undefined && diffScopeRaw !== null) {
    if (typeof diffScopeRaw !== "string" || !DIFF_SCOPES.has(diffScopeRaw)) return null;
    diffScope = diffScopeRaw as PopoutDiffScope;
  }
  const baseRefRaw = record["baseRef"];
  let baseRef: string | undefined;
  if (baseRefRaw !== undefined && baseRefRaw !== null) {
    if (!validBaseRef(baseRefRaw)) return null;
    baseRef = baseRefRaw;
  }
  const turnIdRaw = record["turnId"];
  let turnId: string | undefined;
  if (turnIdRaw !== undefined && turnIdRaw !== null) {
    if (!validId(turnIdRaw, 256)) return null;
    turnId = turnIdRaw;
  }
  return {
    ...base,
    surface: "diff",
    ...(environmentId !== undefined ? { environmentId } : {}),
    ...(targetPath !== undefined ? { targetPath } : {}),
    ...(diffScope !== undefined ? { diffScope } : {}),
    ...(baseRef !== undefined ? { baseRef } : {}),
    ...(turnId !== undefined ? { turnId } : {}),
  };
}

/** A handed right panel tab is one surface's JSON; the main page checks it (apps/web rightPanel/panelHandoff.ts). */
const MAX_PANEL_TAB_LENGTH = 16_384;

/** What a popout's close request asks besides closing. With dock, link shows the thread in the main window, with the right
 * panel tab the popout handed over; keepOpen (only with it) leaves the popout. */
export function parsePopoutDock(raw: unknown, ref: ThreadPopoutRef): { readonly keepOpen: boolean; readonly link: DesktopThreadDeepLink | null } {
  const { dock, keepOpen, panelTab } = raw as Record<string, unknown>;
  if (dock !== true) return { keepOpen: false, link: null };
  return {
    keepOpen: keepOpen === true,
    link: {
      kind: "thread",
      threadId: threadOpenKey(ref),
      url: GOAT_THREAD_LINK_PREFIX + encodeURIComponent(ref.threadId),
      ...(typeof panelTab === "string" && panelTab.length <= MAX_PANEL_TAB_LENGTH ? { panelTab } : {}),
    },
  };
}

const finite = (value: unknown, min: number, max: number): value is number =>
  typeof value === "number" && Number.isFinite(value) && value >= min && value <= max;

/** A renderer's open request: the thread and, optionally, where the window should go. Null when any field is off. */
export function parseThreadPopoutRequest(raw: unknown): ThreadPopoutRequest | null {
  const ref = parseThreadPopoutRef(raw);
  if (ref === null) return null;
  const bounds = (raw as Record<string, unknown>)["bounds"];
  if (bounds === undefined || bounds === null) return ref;
  if (typeof bounds !== "object" || Array.isArray(bounds)) return null;
  const { x, y, width, height } = bounds as Record<string, unknown>;
  if (!finite(width, 1, 16_384) || !finite(height, 1, 16_384)) return null;
  const hasPosition = x !== undefined || y !== undefined;
  if (hasPosition && (!finite(x, -100_000, 100_000) || !finite(y, -100_000, 100_000))) return null;
  return {
    ...ref,
    bounds: {
      width: Math.round(width),
      height: Math.round(height),
      ...(hasPosition ? { x: Math.round(x as number), y: Math.round(y as number) } : {}),
    },
  };
}

const DEFAULT_SURFACE_ENVIRONMENT_ID = "goat2-local";

/** One popout per thread or per standalone surface target: the registry key of a popout reference. */
export function threadPopoutKey(ref: ThreadPopoutRef): string {
  if (ref.surface === undefined) return JSON.stringify([ref.machineId ?? "", ref.threadId]);
  return JSON.stringify([
    ref.machineId ?? "",
    ref.threadId,
    ref.surface,
    ref.environmentId ?? DEFAULT_SURFACE_ENVIRONMENT_ID,
    ref.targetPath ?? "",
    ref.terminalId ?? "",
    // Another line, turn or comparison is another view: focusing the window that has the old one would not show it.
    ref.line ?? "",
    ref.diffScope ?? "",
    ref.turnId ?? "",
    ref.baseRef ?? "",
  ]);
}

/**
 * The web client's cards key for a thread (@goat2/client threadIdentity threadKey: a remote thread's key names its
 * machine). Notifications and deep links carry this key; threadPopoutWindow.test.ts pins the two together.
 */
export function threadOpenKey(ref: ThreadPopoutRef): string {
  return ref.machineId === null ? ref.threadId : ":remote:" + JSON.stringify([ref.machineId, ref.threadId]);
}

/** The page a popout loads: the app's own origin at THREAD_POPOUT_ROUTE, with machine and optional surface params. */
export function threadPopoutUrl(applicationUrl: string, ref: ThreadPopoutRef): string {
  const app = new URL(applicationUrl);
  const url = new URL(THREAD_POPOUT_ROUTE + encodeURIComponent(ref.threadId), app);
  const params = new URLSearchParams();
  if (ref.machineId !== null) params.set("machine", ref.machineId);
  if (ref.surface !== undefined) {
    params.set("surface", ref.surface);
    if (ref.environmentId !== undefined) params.set("env", ref.environmentId);
    if (ref.targetPath !== undefined) params.set("path", ref.targetPath);
    if (ref.line !== undefined) params.set("line", String(ref.line));
    if (ref.terminalId !== undefined) params.set("terminalId", ref.terminalId);
    if (ref.diffScope !== undefined) params.set("scope", ref.diffScope);
    if (ref.baseRef !== undefined) params.set("baseRef", ref.baseRef);
    if (ref.turnId !== undefined) params.set("turnId", ref.turnId);
    if (ref.cwd !== undefined) params.set("cwd", ref.cwd);
  }
  // A safe-mode launch (window/appearanceSafeMode.ts) keeps custom looks out of its popouts too.
  const safeAppearance = app.searchParams.get("safeAppearance");
  if (safeAppearance !== null) params.set("safeAppearance", safeAppearance);
  url.search = params.size === 0 ? "" : "?" + params.toString();
  url.hash = "";
  return url.toString();
}

function canonicalSearchParams(params: URLSearchParams): string {
  return [...params.entries()]
    .sort(([aKey, aVal], [bKey, bVal]) => (aKey < bKey ? -1 : aKey > bKey ? 1 : aVal < bVal ? -1 : aVal > bVal ? 1 : 0))
    .map(([key, value]) => encodeURIComponent(key) + "=" + encodeURIComponent(value))
    .join("&");
}

/**
 * Where a navigation of a popout's page goes: its own page (exact pathname and canonical query params) stays, a reload;
 * another page of the app opens in the main window (a popout never becomes a second full app with its own saved place);
 * another popout's page is refused (it never loads in the main window); anything else goes to the browser.
 */
export function threadPopoutNavigation(
  url: string,
  ownUrl: string,
  isAppUrl: (url: string) => boolean,
): "stay" | "main-window" | "refuse" | "external" {
  if (!isAppUrl(url)) return "external";
  try {
    const target = new URL(url);
    const own = new URL(ownUrl);
    if (target.pathname === own.pathname && canonicalSearchParams(target.searchParams) === canonicalSearchParams(own.searchParams)) {
      return "stay";
    }
    return target.pathname.startsWith(POPOUT_PATH_PREFIX) ? "refuse" : "main-window";
  } catch {
    return "refuse";
  }
}

const clamp = (value: number, min: number, max: number) => Math.min(Math.max(value, min), Math.max(min, max));
const centerIn = (rect: Rect, area: Rect) =>
  rect.x + rect.width / 2 >= area.x &&
  rect.x + rect.width / 2 < area.x + area.width &&
  rect.y + rect.height / 2 >= area.y &&
  rect.y + rect.height / 2 < area.y + area.height;

/**
 * Where a popout opens: the requested bounds when their centre is on a display, else centred over the main window
 * (or the first display), each further popout THREAD_POPOUT_CASCADE further down and right. Always inside one work
 * area and never smaller than THREAD_POPOUT_MIN_SIZE or larger than that area.
 */
export function threadPopoutBounds(input: {
  readonly requested?: ThreadPopoutBounds | undefined;
  readonly index: number;
  readonly anchor?: Rect | undefined;
  readonly workAreas: ReadonlyArray<Rect>;
  readonly surface?: PopoutSurfaceKind | undefined;
}): Rect {
  const fallbackArea: Rect = { x: 0, y: 0, width: 1440, height: 900 };
  const requested = input.requested;
  const defaultSize = input.surface ? SURFACE_POPOUT_DEFAULT_SIZES[input.surface] : THREAD_POPOUT_DEFAULT_SIZE;
  const positioned =
    requested?.x !== undefined && requested.y !== undefined
      ? { x: requested.x, y: requested.y, width: requested.width, height: requested.height }
      : null;
  const area =
    (positioned ? input.workAreas.find((candidate) => centerIn(positioned, candidate)) : undefined) ??
    (input.anchor ? input.workAreas.find((candidate) => centerIn(input.anchor as Rect, candidate)) : undefined) ??
    input.workAreas[0] ??
    fallbackArea;
  const width = clamp(requested?.width ?? defaultSize.width, THREAD_POPOUT_MIN_SIZE.width, area.width);
  const height = clamp(requested?.height ?? defaultSize.height, THREAD_POPOUT_MIN_SIZE.height, area.height);
  const base = positioned && centerIn(positioned, area)
    ? { x: positioned.x, y: positioned.y }
    : (() => {
        const over = input.anchor && centerIn(input.anchor, area) ? input.anchor : area;
        const step = (input.index % MAX_THREAD_POPOUTS) * THREAD_POPOUT_CASCADE;
        return { x: over.x + Math.round((over.width - width) / 2) + step, y: over.y + Math.round((over.height - height) / 2) + step };
      })();
  return {
    x: clamp(base.x, area.x, area.x + area.width - width),
    y: clamp(base.y, area.y, area.y + area.height - height),
    width,
    height,
  };
}

export interface ThreadPopoutWindowLike {
  isDestroyed(): boolean;
  isMinimized(): boolean;
  restore(): void;
  show(): void;
  focus(): void;
  close(): void;
  once(event: "closed", listener: () => void): unknown;
}

export interface ThreadPopoutManagerDeps<W extends ThreadPopoutWindowLike> {
  /** Builds the popout's window and starts loading its page; index is the number of popouts already open. */
  readonly createWindow: (request: ThreadPopoutRequest, index: number) => W;
  /** The main window's web contents (retained for caller compatibility). */
  readonly mainContents: () => BackgroundThrottlingWebContentsLike | undefined;
  /** The app's SecretCaptureGuard: each popout gets its own holds and cleanup. */
  readonly secretCapture: { register(win: W): void };
  /** Attaches idle memory reclaim so popouts reclaim memory when hidden or under memory pressure. */
  readonly idleReclaim?: { attach(win: W): void };
  /** Retained for caller compatibility; popouts no longer disable main-window background throttling. */
  readonly holdThrottling?: (contents: BackgroundThrottlingWebContentsLike, reason: BackgroundThrottleReason, held: boolean) => void;
  /** A popout closed: the main page takes over the messages its outbox still held (apps/web threadPopoutOutbox.ts). */
  readonly onClosed?: (ref: ThreadPopoutRef) => void;
  readonly log?: (line: string) => void;
}

export interface ThreadPopoutManager<W extends ThreadPopoutWindowLike> {
  /** Opens the thread in its own window, or focuses the window it already has. */
  open(request: ThreadPopoutRequest): ThreadPopoutOpenResult;
  /** Closes the thread's popout; false when it has none. */
  close(ref: ThreadPopoutRef): boolean;
  /**
   * Focuses the popout showing the thread with this cards key (a notification's threadId); false when none does.
   * beforeFocus runs on that window first (a deep link leaves its fullscreen there, window/fullscreenExit.ts).
   */
  focusThread(openKey: string, beforeFocus?: (win: W) => void): boolean;
  /** Whether the window is one of the open popouts. */
  isPopout(win: unknown): boolean;
  /** The thread a popout window shows. */
  refOf(win: unknown): ThreadPopoutRef | null;
  list(): ThreadPopoutRef[];
  windows(): W[];
  /** Closes every popout (the main window closed or the app quits). */
  closeAll(): void;
  /** A new main window: the popouts' hold moves to it from the one that closed. */
  mainWindowChanged(): void;
}

export function createThreadPopoutManager<W extends ThreadPopoutWindowLike>(
  deps: ThreadPopoutManagerDeps<W>,
): ThreadPopoutManager<W> {
  const entries = new Map<string, { readonly ref: ThreadPopoutRef; readonly win: W }>();
  const keyOfWindow = new Map<W, string>();

  const forget = (win: W): void => {
    const key = keyOfWindow.get(win);
    if (key === undefined) return;
    keyOfWindow.delete(win);
    const entry = entries.get(key);
    if (entry?.win === win) entries.delete(key);
    // Only full thread popouts own a thread message outbox to hand back to the main window.
    if (entry?.win === win && entry.ref.surface === undefined) deps.onClosed?.(entry.ref);
  };
  const focus = (win: W): void => {
    if (win.isMinimized()) win.restore();
    win.show();
    win.focus();
  };
  const live = () => [...entries.values()].filter((entry) => !entry.win.isDestroyed());

  return {
    open(request) {
      const key = threadPopoutKey(request);
      const existing = entries.get(key);
      if (existing !== undefined) {
        if (!existing.win.isDestroyed()) {
          focus(existing.win);
          return { ok: true, focused: true };
        }
        forget(existing.win);
      }
      for (const entry of [...entries.values()]) if (entry.win.isDestroyed()) forget(entry.win);
      if (entries.size >= MAX_THREAD_POPOUTS) return { ok: false, reason: "limit", limit: MAX_THREAD_POPOUTS };
      let win: W;
      try {
        win = deps.createWindow(request, entries.size);
      } catch (error) {
        deps.log?.("thread popout not opened: " + String(error));
        return { ok: false, reason: "unavailable" };
      }
      const { bounds: _bounds, ...storedRef } = request;
      entries.set(key, { ref: storedRef, win });
      keyOfWindow.set(win, key);
      deps.secretCapture.register(win);
      deps.idleReclaim?.attach(win);
      win.once("closed", () => forget(win));
      return { ok: true, focused: false };
    },
    close(ref) {
      const entry = entries.get(threadPopoutKey(ref));
      if (entry === undefined) return false;
      if (entry.win.isDestroyed()) forget(entry.win);
      else entry.win.close();
      return true;
    },
    focusThread(openKey, beforeFocus) {
      const entry = live().find((candidate) => candidate.ref.surface === undefined && threadOpenKey(candidate.ref) === openKey);
      if (entry === undefined) return false;
      beforeFocus?.(entry.win);
      focus(entry.win);
      return true;
    },
    isPopout: (win) => keyOfWindow.has(win as W),
    refOf(win) {
      const key = keyOfWindow.get(win as W);
      return key === undefined ? null : (entries.get(key)?.ref ?? null);
    },
    list: () => live().filter((entry) => entry.ref.surface === undefined).map((entry) => entry.ref),
    windows: () => live().map((entry) => entry.win),
    closeAll() {
      for (const entry of [...entries.values()]) {
        if (entry.win.isDestroyed()) forget(entry.win);
        else entry.win.close();
      }
    },
    mainWindowChanged: () => undefined,
  };
}
