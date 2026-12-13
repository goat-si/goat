// Optional `downloads` permission guard:
// - Dynamic 30 s chrome.downloads.onDeterminingFilename listener armed ONLY during active
//   arm_download_guard windows
// - Startup orphan listener cleanup (register + remove no-op on SW boot)
// - Isolates allowed downloads into `goat-downloads/<sessionSlug>/<sanitizedName>`
// - Fail-closed blocks executable extensions (.exe, .msi, .dmg, .pkg, .app, .sh, .bat, .cmd,
//   .ps1, .vbs, .scr, .jar, .apk) -> cancels download and emits download.event { state: "blocked_executable" }
// - Fail-closed data: URI checks (Part 4-2 2.9d): an active document or program by media type or extension ->
//   "blocked_executable"; a malformed header or base64 payload, or more than 25 MiB decoded -> "interrupted"

import {
  BridgeOperationError,
  PROTOCOL_VERSION,
  type DownloadEventFrame,
} from "./protocol.ts";
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";

export const DEFAULT_DOWNLOAD_GUARD_MS = 30_000;
export const MAX_DOWNLOAD_GUARD_MS = 60_000;
/** The largest decoded data: URI payload a guarded download may write. */
export const MAX_DATA_URI_DOWNLOAD_BYTES = 25 * 1024 * 1024;
const MAX_DATA_URI_HEADER_CHARS = 512;
const MIME_TOKEN_RE = /^[a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+$/u;
const BASE64_PAYLOAD_RE = /^[A-Za-z0-9+/]*={0,2}$/u;
const DANGEROUS_DATA_URI_MIME_TYPES: ReadonlySet<string> = new Set([
  "text/html", "application/xhtml+xml", "image/svg+xml", "application/x-msdownload", "application/x-msdos-program",
  "application/x-executable", "application/x-mach-binary", "application/x-elf", "application/x-sh", "application/x-shellscript",
  "application/x-csh", "application/x-bat", "application/x-apple-diskimage", "application/vnd.microsoft.portable-executable",
  "application/java-archive", "application/vnd.android.package-archive", "application/x-msi", "application/x-hta", "application/hta",
]);
const DANGEROUS_DATA_URI_EXTENSIONS: ReadonlySet<string> = new Set([
  ".exe", ".msi", ".dmg", ".pkg", ".app", ".sh", ".bash", ".zsh", ".bat", ".cmd", ".ps1", ".vbs", ".vbe", ".js", ".mjs", ".cjs",
  ".jse", ".scr", ".jar", ".apk", ".hta", ".com", ".pif", ".cpl", ".reg", ".lnk", ".command", ".tool", ".workflow",
  ".html", ".htm", ".xhtml", ".svg", ".svgz", ".mhtml", ".mht",
]);

export const BLOCKED_EXECUTABLE_EXTENSIONS: ReadonlySet<string> = new Set([
  ".exe",
  ".msi",
  ".dmg",
  ".pkg",
  ".app",
  ".sh",
  ".bat",
  ".cmd",
  ".ps1",
  ".vbs",
  ".scr",
  ".jar",
  ".apk",
]);

export function sanitizeSessionSlug(rawSlug: string): string {
  const cleaned = rawSlug
    .trim()
    .replace(/[^a-zA-Z0-9_-]+/gu, "-")
    .replace(/^-+|-+$/gu, "")
    .slice(0, 48);
  return cleaned.length > 0 ? cleaned : "session";
}

export function sanitizeDownloadFilename(rawName: string): string {
  // Take final path segment across both POSIX and Windows separators
  const normalized = rawName.replace(/\\/gu, "/");
  const segments = normalized.split("/").filter((s) => s.length > 0 && s !== "." && s !== "..");
  const base = segments[segments.length - 1] ?? "download";

  const parts: string[] = [];
  for (const ch of base) {
    const cp = ch.codePointAt(0);
    if (cp === undefined || cp < 0x20 || cp === 0x7f) continue;
    if ('<>:"|?*'.includes(ch)) {
      parts.push("_");
    } else {
      parts.push(ch);
    }
  }
  const safe = parts.join("").replace(/^\.+/u, "").trim();
  if (safe.length === 0) {
    return "download";
  }
  return safe.slice(0, 180);
}

export function isBlockedExecutableFilename(filename: string): boolean {
  const safe = sanitizeDownloadFilename(filename).replace(/[. ]+$/u, "").toLowerCase();
  for (const ext of BLOCKED_EXECUTABLE_EXTENSIONS) {
    if (safe.endsWith(ext)) {
      return true;
    }
  }
  return false;
}

const isDangerousMimeType = (raw: string): boolean => {
  const mime = (raw.split(";")[0] ?? "").trim().toLowerCase();
  return DANGEROUS_DATA_URI_MIME_TYPES.has(mime) || mime.includes("javascript") || mime.includes("ecmascript");
};

/**
 * Fail-closed verdict on a data: URI download (RFC 2397): "ok", "blocked_executable" for an active document or program
 * (header media type, Chrome's reported type, or the saved name's casefolded extension), "interrupted" for a malformed
 * header (no comma within 512 characters, control characters, bad media type), a base64 payload whose length is not a
 * multiple of 4 or that holds other characters, or a decoded size over maxBytes.
 */
export function classifyDataUriDownload(
  url: string,
  filename: string,
  reportedMime: string | undefined,
  maxBytes: number = MAX_DATA_URI_DOWNLOAD_BYTES,
): "ok" | "blocked_executable" | "interrupted" {
  if (!/^data:/iu.test(url)) return "interrupted";
  const comma = url.indexOf(",", 5);
  if (comma < 0 || comma - 5 > MAX_DATA_URI_HEADER_CHARS) return "interrupted";
  const header = url.slice(5, comma);
  if (/[\u0000-\u001f\u007f]/u.test(header)) return "interrupted";
  const params = header.split(";").map((part) => part.trim());
  const base64 = params.length > 1 && params[params.length - 1]?.toLowerCase() === "base64";
  const declared = (params[0] ?? "").toLowerCase();
  if (declared.length > 0 && !MIME_TOKEN_RE.test(declared)) return "interrupted";
  const payloadLength = url.length - comma - 1;
  let decodedBytes = payloadLength;
  if (base64) {
    if (payloadLength % 4 !== 0) return "interrupted";
    decodedBytes = (payloadLength / 4) * 3 - (url.endsWith("==") ? 2 : url.endsWith("=") ? 1 : 0);
  }
  if (decodedBytes > maxBytes) return "interrupted";
  if (base64 && !BASE64_PAYLOAD_RE.test(url.slice(comma + 1))) return "interrupted";
  if (isDangerousMimeType(declared) || isDangerousMimeType(reportedMime ?? "")) return "blocked_executable";
  const safe = sanitizeDownloadFilename(filename).replace(/[. ]+$/u, "").toLowerCase();
  const dot = safe.lastIndexOf(".");
  return dot > 0 && DANGEROUS_DATA_URI_EXTENSIONS.has(safe.slice(dot)) ? "blocked_executable" : "ok";
}

export function buildIsolatedDownloadPath(sessionSlug: string, rawFilename: string): string {
  return `goat-downloads/${sanitizeSessionSlug(sessionSlug)}/${sanitizeDownloadFilename(rawFilename)}`;
}

export type FilenameListener = (
  item: chrome.downloads.DownloadItem,
  suggest: (suggestion?: chrome.downloads.FilenameSuggestion) => void,
) => boolean | undefined;

export type DownloadChangedListener = (delta: chrome.downloads.DownloadDelta) => void;

export interface DownloadsChromeApi {
  readonly hasDownloadsPermission: () => Promise<boolean>;
  readonly hasNotificationsPermission: () => Promise<boolean>;
  readonly cancelDownload: (downloadId: number) => Promise<void>;
  readonly addDeterminingFilenameListener: (fn: FilenameListener) => void;
  readonly removeDeterminingFilenameListener: (fn: FilenameListener) => void;
  readonly addChangedListener: (fn: DownloadChangedListener) => void;
  readonly removeChangedListener: (fn: DownloadChangedListener) => void;
  readonly notifyBlocked?: (title: string, message: string) => void;
}

interface ActiveGuardWindow {
  readonly tabId: number;
  readonly sessionSlug: string;
  readonly expiresAtMs: number;
  timer: ReturnType<typeof setTimeout>;
}

interface TrackedDownload {
  readonly tabId: number;
  readonly filename: string;
  readonly mime: string | undefined;
  readonly totalBytes: number | undefined;
}

export class DownloadGuardManager {
  private readonly api: DownloadsChromeApi;
  private readonly emitDownloadEvent: (frame: DownloadEventFrame) => void;
  private readonly clock: ClockAdapter;

  private readonly windows = new Map<number, ActiveGuardWindow>();
  private readonly trackedDownloads = new Map<number, TrackedDownload>();
  private filenameListenerAttached = false;
  private changedListenerAttached = false;

  private readonly boundDeterminingFilename: FilenameListener;
  private readonly boundChanged: DownloadChangedListener;

  constructor(
    api: DownloadsChromeApi,
    emitDownloadEvent: (frame: DownloadEventFrame) => void,
    clock: ClockAdapter = SYSTEM_CLOCK,
  ) {
    this.api = api;
    this.emitDownloadEvent = emitDownloadEvent;
    this.clock = clock;
    this.boundDeterminingFilename = (item, suggest) => this.handleDeterminingFilename(item, suggest);
    this.boundChanged = (delta) => this.handleDownloadChanged(delta);
  }

  isListenerAttached(): boolean {
    return this.filenameListenerAttached;
  }

  isChangedListenerAttached(): boolean {
    return this.changedListenerAttached;
  }

  activeWindowCount(): number {
    return this.windows.size;
  }

  /**
   * Register and immediately remove a no-op `onDeterminingFilename` listener on SW boot
   * to flush any orphaned listener registration left behind after an abrupt SW crash.
   */
  async cleanupOrphanListenerOnBoot(): Promise<boolean> {
    const granted = await this.api.hasDownloadsPermission().catch(() => false);
    if (!granted) return false;
    const noop: FilenameListener = () => undefined;
    try {
      this.api.addDeterminingFilenameListener(noop);
      this.api.removeDeterminingFilenameListener(noop);
      return true;
    } catch {
      return false;
    }
  }

  /**
   * Arm the dynamic download isolation guard for `tabId` over a bounded window (default 30 s).
   */
  async armDownloadGuard(
    tabId: number,
    sessionSlug: string,
    durationMs: number = DEFAULT_DOWNLOAD_GUARD_MS,
  ): Promise<{ readonly armed: true; readonly durationMs: number }> {
    const granted = await this.api.hasDownloadsPermission().catch(() => false);
    if (!granted) {
      throw new BridgeOperationError({
        code: "downloads_permission_required",
        message:
          "Optional 'downloads' permission is not enabled. Enable it in GOAT Browser Bridge Options.",
        nothingSent: true,
      });
    }

    const boundedMs = Math.max(
      1_000,
      Math.min(MAX_DOWNLOAD_GUARD_MS, Math.floor(durationMs || DEFAULT_DOWNLOAD_GUARD_MS)),
    );
    const existing = this.windows.get(tabId);
    if (existing) {
      this.clock.clearTimeout(existing.timer);
    }

    const cleanSlug = sanitizeSessionSlug(sessionSlug);
    const timer = this.clock.setTimeout(() => {
      this.disarmTab(tabId);
    }, boundedMs);

    this.windows.set(tabId, {
      tabId,
      sessionSlug: cleanSlug,
      expiresAtMs: this.clock.monoNow() + boundedMs,
      timer,
    });

    this.attachListenersIfNeeded();
    return { armed: true, durationMs: boundedMs };
  }

  disarmTab(tabId: number): void {
    const existing = this.windows.get(tabId);
    if (existing) {
      this.clock.clearTimeout(existing.timer);
      this.windows.delete(tabId);
    }
    this.detachListenersIfIdle();
  }

  disarmAll(): void {
    for (const win of this.windows.values()) {
      this.clock.clearTimeout(win.timer);
    }
    this.windows.clear();
    this.trackedDownloads.clear();
    this.detachListenersIfIdle();
  }

  private attachListenersIfNeeded(): void {
    if (!this.filenameListenerAttached) {
      this.api.addDeterminingFilenameListener(this.boundDeterminingFilename);
      this.filenameListenerAttached = true;
    }
    if (!this.changedListenerAttached) {
      this.api.addChangedListener(this.boundChanged);
      this.changedListenerAttached = true;
    }
  }

  private detachListenersIfIdle(): void {
    if (this.filenameListenerAttached && this.windows.size === 0) {
      this.api.removeDeterminingFilenameListener(this.boundDeterminingFilename);
      this.filenameListenerAttached = false;
    }
    // Keep onChanged attached until all in-flight tracked downloads complete or interrupt.
    if (this.changedListenerAttached && this.windows.size === 0 && this.trackedDownloads.size === 0) {
      this.api.removeChangedListener(this.boundChanged);
      this.changedListenerAttached = false;
    }
  }

  private handleDeterminingFilename(
    item: chrome.downloads.DownloadItem,
    suggest: (suggestion?: chrome.downloads.FilenameSuggestion) => void,
  ): boolean | undefined {
    const active = this.selectLatestActiveWindow();
    if (!active) {
      // No active guard window; let Chrome handle unrelated user downloads normally.
      suggest();
      return undefined;
    }

    const dataVerdict = /^\s*data:/iu.test(item.url) ? classifyDataUriDownload(item.url.trimStart(), item.filename, item.mime) : "ok";
    if (dataVerdict !== "ok" || isBlockedExecutableFilename(item.filename)) {
      const safeName = sanitizeDownloadFilename(item.filename);
      // Return `true` so Chrome waits for `cancelDownload` to finish before finalizing filename.
      void this.api
        .cancelDownload(item.id)
        .catch(() => {})
        .finally(() => {
          suggest();
        });
      this.emitDownloadEvent({
        v: PROTOCOL_VERSION,
        t: "download.event",
        tabId: active.tabId,
        downloadId: String(item.id),
        filename: safeName,
        state: dataVerdict === "interrupted" ? "interrupted" : "blocked_executable",
        ...(item.mime !== undefined ? { mime: item.mime } : {}),
        ...(item.totalBytes !== undefined && item.totalBytes >= 0
          ? { totalBytes: item.totalBytes }
          : {}),
      });
      if (dataVerdict !== "interrupted") void this.notifyExecutableBlocked(safeName);
      return true;
    }

    const isolatedPath = buildIsolatedDownloadPath(active.sessionSlug, item.filename);
    suggest({ filename: isolatedPath, conflictAction: "uniquify" });

    this.trackedDownloads.set(item.id, {
      tabId: active.tabId,
      filename: isolatedPath,
      mime: item.mime,
      totalBytes: item.totalBytes !== undefined && item.totalBytes >= 0 ? item.totalBytes : undefined,
    });

    this.emitDownloadEvent({
      v: PROTOCOL_VERSION,
      t: "download.event",
      tabId: active.tabId,
      downloadId: String(item.id),
      filename: isolatedPath,
      state: "in_progress",
      ...(item.mime !== undefined ? { mime: item.mime } : {}),
      ...(item.totalBytes !== undefined && item.totalBytes >= 0
        ? { totalBytes: item.totalBytes }
        : {}),
    });
    return undefined;
  }

  private handleDownloadChanged(delta: chrome.downloads.DownloadDelta): void {
    const tracked = this.trackedDownloads.get(delta.id);
    if (!tracked) return;

    const currentState = delta.state?.current;
    if (currentState !== "complete" && currentState !== "interrupted") {
      return;
    }

    this.trackedDownloads.delete(delta.id);
    const filename = delta.filename?.current ?? tracked.filename;
    const mime = delta.mime?.current ?? tracked.mime;
    const totalBytes = delta.totalBytes?.current ?? tracked.totalBytes;

    this.emitDownloadEvent({
      v: PROTOCOL_VERSION,
      t: "download.event",
      tabId: tracked.tabId,
      downloadId: String(delta.id),
      filename,
      state: currentState,
      ...(mime !== undefined ? { mime } : {}),
      ...(totalBytes !== undefined && totalBytes >= 0 ? { totalBytes } : {}),
    });
    this.detachListenersIfIdle();
  }

  private selectLatestActiveWindow(): ActiveGuardWindow | undefined {
    const now = this.clock.monoNow();
    let best: ActiveGuardWindow | undefined;
    for (const win of this.windows.values()) {
      if (win.expiresAtMs < now) continue;
      if (!best || win.expiresAtMs > best.expiresAtMs) {
        best = win;
      }
    }
    return best;
  }

  private async notifyExecutableBlocked(filename: string): Promise<void> {
    if (!this.api.notifyBlocked) return;
    const canNotify = await this.api.hasNotificationsPermission().catch(() => false);
    if (canNotify) {
      this.api.notifyBlocked(
        "Blocked executable download",
        `GOAT Browser Bridge cancelled "${filename}" for safety.`,
      );
    }
  }
}
