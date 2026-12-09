import type { OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import type { WorkLogToolLifecycleStatus } from "@goat/client-runtime/work-log/presentation";

/** Maximum thumbnails rendered for a single screen cell (matches contracts SCREEN_CELL_MAX_IMAGES). */
export const SCREEN_CELL_MAX_IMAGES = 4;

export type ScreenCellStatus = "running" | "completed" | "failed" | "blocked" | "cancelled";

export type ScreenCellAction =
  | "open"
  | "observe"
  | "input"
  | "launch"
  | "mixed"
  | "click"
  | "type"
  | "navigate"
  | "capture"
  | "scroll"
  | "inspect"
  | "run";

export type ScreenCellDiagnosticKind =
  | "deadline"
  | "resource_exhausted"
  | "blocked"
  | "failed"
  | "cancelled";

export interface ScreenCellImage {
  readonly attachmentId: string;
  readonly width: number;
  readonly height: number;
  readonly mimeType: "image/png" | "image/jpeg";
}

export interface ScreenCellTimelineModel {
  readonly title: string;
  readonly usesActionFallbackTitle: boolean;
  readonly targetLabel: string | null;
  readonly targetKind: "browser" | "desktop" | "site" | "app" | "phone" | null;
  readonly iconHash: string | null;
  readonly activityLabel: string | null;
  readonly actionCount: number | null;
  readonly action: ScreenCellAction;
  readonly status: ScreenCellStatus;
  readonly durationMs: number | null;
  readonly durationLabel: string | null;
  readonly images: ReadonlyArray<ScreenCellImage>;
  readonly diagnosticNote: string | null;
  readonly diagnosticKind: ScreenCellDiagnosticKind | null;
  readonly diagnosticIsCustom: boolean;
}

const SCREEN_RUN_TOOL_RE =
  /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?(?:goat_)?screen[._]run$/iu;

const ATTACHMENT_ID_RE = /^[A-Za-z0-9._-]{1,128}$/u;

const INTERNAL_METACOPY_RE =
  /\b(?:screen_run|goat_screen_run|mcp__goat__goat_screen_run|screen_cell|dynamic_tool|cua-driver|cua_driver|turn_item|tool_call|structuredContent)\b/iu;

const SECRET_VALUE_RE =
  /(?:bearer\s+[A-Za-z0-9._~+/-]{8,}|(?:password|passwd|secret|token|api[_-]?key|authorization|typed[_-]?text|auth[_-]?token|pty[_-]?auth[_-]?token|trace[_-]?auth[_-]?token)\s*[:=]\s*\S+|\b(?:sk-[A-Za-z0-9_-]{10,}|ghp_[A-Za-z0-9]{10,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{12,}|eyJ[A-Za-z0-9_-]{12,}\.[A-Za-z0-9_-]{8,})\b)/iu;

const STACK_FRAME_RE = /\s+at\s+(?:[A-Za-z0-9_$.<>]+\s+\(|\/|[A-Za-z]:\\)/u;

const CONTROL_CHARS_RE = /[\u0000-\u001F\u007F]/gu;

const ACTION_FALLBACK_TITLES: Readonly<Record<ScreenCellAction, string>> = {
  open: "Open page",
  observe: "Inspect page",
  input: "Interact with page",
  launch: "Launch app",
  mixed: "Run browser step",
  click: "Click",
  type: "Type",
  navigate: "Navigate",
  capture: "Capture screen",
  scroll: "Scroll",
  inspect: "Inspect page",
  run: "Run browser step",
};

const DIAGNOSTIC_FALLBACKS: Readonly<Record<ScreenCellDiagnosticKind, string>> = {
  deadline: "Step timed out before finishing.",
  resource_exhausted: "Step reached its resource limit.",
  blocked: "Step was blocked by permissions or focus.",
  failed: "Step could not be completed.",
  cancelled: "Step was cancelled.",
};

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function unwrapInputRecord(rawInput: unknown): Record<string, unknown> | undefined {
  const rec = asRecord(rawInput);
  if (!rec) return undefined;
  if (rec.arguments !== undefined) {
    const args = asRecord(rec.arguments);
    if (args) return args;
  }
  return rec;
}

function unwrapOutputRecord(rawOutput: unknown): Record<string, unknown> | undefined {
  const rec = asRecord(rawOutput);
  if (!rec) return undefined;
  const structured = asRecord(rec.structuredContent);
  return structured ?? rec;
}

function cleanText(raw: unknown, maxLength: number): string | null {
  if (typeof raw !== "string") return null;
  const normalized = raw
    .replace(CONTROL_CHARS_RE, " ")
    .replace(/\u2014/gu, " - ")
    .replace(/\s+/gu, " ")
    .trim();
  if (normalized.length === 0) return null;
  if (normalized.length <= maxLength) return normalized;
  return `${normalized.slice(0, maxLength - 1).trimEnd()}…`;
}

function looksLikeJsonDump(text: string): boolean {
  const trimmed = text.trim();
  return (
    (trimmed.startsWith("{") && trimmed.endsWith("}")) ||
    (trimmed.startsWith("[") && trimmed.endsWith("]")) ||
    /^\{[\s]*"[^"]+"\s*:/u.test(trimmed)
  );
}

/**
 * Validates and sanitizes a candidate user-facing title for a ScreenCell.
 * Rejects internal metacopy, JSON payloads, and secret/credential fragments.
 */
export function sanitizeScreenCellTitle(raw: unknown): string | null {
  const cleaned = cleanText(raw, 120);
  if (cleaned === null) return null;
  if (looksLikeJsonDump(cleaned)) return null;
  if (INTERNAL_METACOPY_RE.test(cleaned)) return null;
  if (SECRET_VALUE_RE.test(cleaned)) return null;
  return cleaned;
}

/** Normalizes a ScreenCell action kind into a supported display action. */
export function normalizeScreenCellAction(raw: unknown): ScreenCellAction {
  if (typeof raw !== "string") return "run";
  const normalized = raw.trim().toLowerCase();
  switch (normalized) {
    case "open":
      return "open";
    case "observe":
      return "observe";
    case "input":
      return "input";
    case "launch":
    case "launch_app":
      return "launch";
    case "mixed":
      return "mixed";
    case "click":
    case "double_click":
    case "right_click":
      return "click";
    case "type":
    case "type_text":
    case "press_key":
    case "hotkey":
      return "type";
    case "navigate":
    case "goto":
    case "url":
      return "navigate";
    case "capture":
    case "screenshot":
    case "capture_screen":
      return "capture";
    case "scroll":
      return "scroll";
    case "inspect":
    case "read":
    case "snapshot":
      return "inspect";
    default:
      return "run";
  }
}

/** Default human-readable English title for a ScreenCell action. */
export function screenCellActionFallbackTitle(action: ScreenCellAction): string {
  return ACTION_FALLBACK_TITLES[action];
}

/** Extracts a safe hostname from an http(s) URL without credentials, paths, or query params. */
export function extractSafeHostname(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > 2048) return null;
  if (SECRET_VALUE_RE.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    if (parsed.username.length > 0 || parsed.password.length > 0) return null;
    const host = parsed.hostname.trim();
    if (host.length === 0 || host.length > 120) return null;
    return host;
  } catch {
    return null;
  }
}

/** Maps a browser/desktop engine token to a user-friendly label without internal engine names. */
export function formatScreenCellEngine(
  raw: unknown,
): { readonly label: string; readonly kind: "browser" | "desktop" | "app" } | null {
  if (typeof raw !== "string") return null;
  const normalized = raw.trim().toLowerCase();
  if (normalized.length === 0) return null;
  switch (normalized) {
    case "aside":
    case "ego":
    case "builtin":
    case "browser":
    case "chromium":
      return { label: "Browser", kind: "browser" };
    case "desktop":
    case "native":
    case "os":
      return { label: "Desktop", kind: "desktop" };
    case "safari":
      return { label: "Safari", kind: "app" };
    case "chrome":
      return { label: "Chrome", kind: "app" };
    case "firefox":
      return { label: "Firefox", kind: "app" };
    case "arc":
      return { label: "Arc", kind: "app" };
    default:
      return null;
  }
}

const SURFACE_ICON_HASH_RE = /^[0-9a-f]{64}$/u;

function cleanSurfaceIconHash(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  return SURFACE_ICON_HASH_RE.test(trimmed) ? trimmed : null;
}

function extractTargetFromScreenRun(
  screenRunRecord: Record<string, unknown> | undefined,
): {
  readonly label: string | null;
  readonly kind: ScreenCellTimelineModel["targetKind"];
  readonly iconHash: string | null;
} | null {
  if (!screenRunRecord) return null;
  const targets = Array.isArray(screenRunRecord.targets) ? screenRunRecord.targets : [];
  for (let i = targets.length - 1; i >= 0; i -= 1) {
    const entry = asRecord(targets[i]);
    if (!entry) continue;
    const rawKind = typeof entry.kind === "string" ? entry.kind.trim().toLowerCase() : "";
    const safeLabel = sanitizeScreenCellTitle(entry.label);
    if (!safeLabel) continue;
    const capped = safeLabel.length > 60 ? `${safeLabel.slice(0, 59).trimEnd()}…` : safeLabel;
    const iconHash = cleanSurfaceIconHash(entry.iconHash);
    if (rawKind === "phone") return { label: capped, kind: "phone", iconHash };
    if (rawKind === "app") return { label: capped, kind: "app", iconHash };
    if (rawKind === "tab") return { label: capped, kind: "site", iconHash };
  }
  const calls = Array.isArray(screenRunRecord.calls) ? screenRunRecord.calls : [];
  for (let i = calls.length - 1; i >= 0; i -= 1) {
    const call = asRecord(calls[i]);
    const subject = asRecord(call?.subject);
    if (!subject) continue;
    const rawKind = typeof subject.kind === "string" ? subject.kind.trim().toLowerCase() : "";
    const safeLabel = sanitizeScreenCellTitle(subject.label);
    if (!safeLabel) continue;
    const capped = safeLabel.length > 60 ? `${safeLabel.slice(0, 59).trimEnd()}…` : safeLabel;
    const iconHash = cleanSurfaceIconHash(subject.iconHash);
    if (rawKind === "phone") return { label: capped, kind: "phone", iconHash };
    if (rawKind === "app") return { label: capped, kind: "app", iconHash };
    if (rawKind === "tab") return { label: capped, kind: "site", iconHash };
  }
  return null;
}

function formatSurfaceActivityVerb(
  token: string,
  targetKind: ScreenCellTimelineModel["targetKind"],
  running: boolean,
): string | null {
  const normalized = token.trim().toLowerCase();
  const isBrowser = targetKind === "site" || targetKind === "browser";
  switch (normalized) {
    case "open_tab":
    case "navigate_tab":
    case "opentab":
    case "navigatetab":
    case "navigate":
    case "open":
      return running ? "Navigating" : "Navigated";
    case "read_page":
    case "readpage":
    case "tab_status":
    case "tabstatus":
      return running ? "Reading" : "Read";
    case "reload_tab":
    case "reloadtab":
    case "reload":
      return running ? "Reloading" : "Reloaded";
    case "click":
    case "right_click":
    case "rightclick":
    case "hover":
    case "drag":
      return running ? "Clicking" : "Clicked";
    case "type_text":
    case "typetext":
    case "type":
    case "phone_type":
    case "phonetype":
      return running ? "Typing" : "Typed";
    case "tab_fill_secret":
    case "tab_fill_login":
    case "phone_fill_secret":
    case "phonefillsecret":
      return running ? "Filling form" : "Filled form";
    case "scroll":
      return running ? "Scrolling" : "Scrolled";
    case "launch_app":
    case "launchapp":
    case "launch":
    case "phone_open_app":
    case "phoneopenapp":
      return running ? "Opening app" : "Opened app";
    case "bring_to_front":
    case "bringtofront":
      return running ? "Focusing" : "Focused";
    case "press_key":
    case "presskey":
    case "phone_press":
    case "phonepress":
    case "phone_press_key":
    case "phonepresskey":
      return running ? "Pressing key" : "Pressed key";
    case "phone_tap":
    case "phonetap":
    case "tap":
      return running ? "Tapping" : "Tapped";
    case "phone_swipe":
    case "phoneswipe":
    case "swipe":
      return running ? "Swiping" : "Swiped";
    case "wait_for":
    case "waitfor":
    case "phone_wait_for":
    case "phonewaitfor":
    case "phone_wait_stable":
    case "phonewaitstable":
      return running ? "Waiting" : "Waited";
    case "observe":
    case "screenshot":
    case "phone_observe":
    case "phoneobserve":
    case "phone_describe":
    case "phonedescribe":
      return running ? (isBrowser ? "Reading" : "Observing") : isBrowser ? "Read" : "Observed";
    default:
      return null;
  }
}

function deriveActivityLabel(
  screenRunRecord: Record<string, unknown> | undefined,
  action: ScreenCellAction,
  targetKind: ScreenCellTimelineModel["targetKind"],
  status: ScreenCellStatus,
): string | null {
  const running = status === "running";
  if (screenRunRecord) {
    const calls = Array.isArray(screenRunRecord.calls) ? screenRunRecord.calls : [];
    for (let i = calls.length - 1; i >= 0; i -= 1) {
      const call = asRecord(calls[i]);
      const method = typeof call?.method === "string" ? call.method : "";
      const verb = formatSurfaceActivityVerb(method, targetKind, running);
      if (verb !== null) return verb;
    }
    const steps = Array.isArray(screenRunRecord.steps) ? screenRunRecord.steps : [];
    for (let i = steps.length - 1; i >= 0; i -= 1) {
      const step = typeof steps[i] === "string" ? steps[i] : "";
      const verb = formatSurfaceActivityVerb(step, targetKind, running);
      if (verb !== null) return verb;
    }
    if (typeof screenRunRecord.action === "string") {
      const verb = formatSurfaceActivityVerb(screenRunRecord.action, targetKind, running);
      if (verb !== null) return verb;
    }
  }
  return formatSurfaceActivityVerb(action, targetKind, running);
}

function extractTarget(
  inputRecord: Record<string, unknown> | undefined,
  outputRecord: Record<string, unknown> | undefined,
  screenRunRecord?: Record<string, unknown> | undefined,
): {
  readonly label: string | null;
  readonly kind: ScreenCellTimelineModel["targetKind"];
  readonly iconHash: string | null;
} {
  const fromScreenRun = extractTargetFromScreenRun(screenRunRecord);
  if (fromScreenRun !== null) return fromScreenRun;

  const urlCandidates = [
    outputRecord?.url,
    inputRecord?.url,
    outputRecord?.siteOrigin,
    inputRecord?.siteOrigin,
    outputRecord?.origin,
    inputRecord?.origin,
  ];
  for (const candidate of urlCandidates) {
    const host = extractSafeHostname(candidate);
    if (host !== null) return { label: host, kind: "site", iconHash: null };
  }

  const appCandidates = [
    outputRecord?.appName,
    outputRecord?.app_name,
    inputRecord?.appName,
    inputRecord?.app_name,
    outputRecord?.app,
    inputRecord?.app,
    outputRecord?.targetLabel,
    inputRecord?.targetLabel,
    outputRecord?.windowTitle,
    outputRecord?.window_title,
  ];
  for (const candidate of appCandidates) {
    const safeApp = sanitizeScreenCellTitle(candidate);
    if (safeApp !== null) {
      const capped = safeApp.length > 60 ? `${safeApp.slice(0, 59).trimEnd()}…` : safeApp;
      return { label: capped, kind: "app", iconHash: null };
    }
  }

  const engineCandidates = [inputRecord?.engine, outputRecord?.engine];
  for (const candidate of engineCandidates) {
    const engine = formatScreenCellEngine(candidate);
    if (engine !== null) return { label: engine.label, kind: engine.kind, iconHash: null };
  }

  return { label: null, kind: null, iconHash: null };
}

/** Normalizes raw ScreenCell status and item lifecycle status into a 5-state timeline status. */
export function normalizeScreenCellStatus(
  rawCellStatus: unknown,
  itemStatus: string | undefined,
  workLogStatus?: WorkLogToolLifecycleStatus,
): ScreenCellStatus {
  if (typeof rawCellStatus === "string") {
    switch (rawCellStatus.trim().toLowerCase()) {
      case "completed":
      case "succeeded":
      case "ok":
        return "completed";
      case "running":
      case "in_progress":
      case "pending":
        return "running";
      case "failed":
      case "error":
      case "deadline":
      case "timeout":
      case "resource_exhausted":
        return "failed";
      case "blocked":
      case "denied":
      case "refused":
      case "permission_denied":
        return "blocked";
      case "stopped":
      case "cancelled":
      case "canceled":
      case "aborted":
        return "cancelled";
      default:
        break;
    }
  }

  if (workLogStatus !== undefined) {
    switch (workLogStatus) {
      case "inProgress":
        return "running";
      case "completed":
        return "completed";
      case "failed":
        return "failed";
      case "declined":
        return "blocked";
      case "stopped":
        return "cancelled";
    }
  }

  switch (itemStatus) {
    case "pending":
    case "running":
    case "waiting":
      return "running";
    case "failed":
      return "failed";
    case "cancelled":
      return "cancelled";
    case "completed":
    default:
      return "completed";
  }
}

/** Formats a finite positive millisecond duration for tabular timeline display. */
export function formatScreenCellDuration(durationMs: unknown): string | null {
  if (typeof durationMs !== "number" || !Number.isFinite(durationMs) || durationMs <= 0) {
    return null;
  }
  if (durationMs < 1000) {
    return `${Math.round(durationMs)} ms`;
  }
  if (durationMs < 60_000) {
    return `${(durationMs / 1000).toFixed(1)} s`;
  }
  const minutes = Math.floor(durationMs / 60_000);
  const seconds = Math.round((durationMs % 60_000) / 1000);
  return seconds > 0 ? `${minutes}m ${seconds}s` : `${minutes}m`;
}

/** Validates and caps ScreenCell image references at SCREEN_CELL_MAX_IMAGES (4). */
export function extractScreenCellImages(rawImages: unknown): ReadonlyArray<ScreenCellImage> {
  if (!Array.isArray(rawImages)) return [];
  const seen = new Set<string>();
  const images: Array<ScreenCellImage> = [];
  for (const entry of rawImages) {
    if (images.length >= SCREEN_CELL_MAX_IMAGES) break;
    const rec = asRecord(entry);
    if (!rec) continue;
    const attachmentId = typeof rec.attachmentId === "string" ? rec.attachmentId.trim() : "";
    if (!ATTACHMENT_ID_RE.test(attachmentId) || seen.has(attachmentId)) continue;
    const rawMime = typeof rec.mimeType === "string" ? rec.mimeType.trim().toLowerCase() : "";
    const mimeType: "image/png" | "image/jpeg" =
      rawMime === "image/jpeg" || rawMime === "image/jpg" ? "image/jpeg" : "image/png";
    const width =
      typeof rec.width === "number" && Number.isFinite(rec.width) && rec.width > 0
        ? Math.round(rec.width)
        : 1280;
    const height =
      typeof rec.height === "number" && Number.isFinite(rec.height) && rec.height > 0
        ? Math.round(rec.height)
        : 800;
    seen.add(attachmentId);
    images.push({ attachmentId, width, height, mimeType });
  }
  return images;
}

/** Sanitizes an image URI before passing it to native image loading. */
export function sanitizeScreenCellImageUri(uri: string | null | undefined): string | null {
  if (typeof uri !== "string") return null;
  const trimmed = uri.trim();
  if (trimmed.length === 0) return null;
  if (/^https?:\/\//iu.test(trimmed)) return trimmed;
  if (/^file:\/\//iu.test(trimmed)) return trimmed;
  if (/^data:image\/(?:png|jpeg|jpg|webp);base64,/iu.test(trimmed)) return trimmed;
  return null;
}

/** Sanitizes an error or diagnostic note so stack traces, JSON, and secrets never render. */
export function sanitizeScreenCellDiagnostic(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const firstLine = raw.split(/\r?\n/u)[0] ?? "";
  const withoutStack = firstLine.replace(STACK_FRAME_RE, "").trim();
  const cleaned = cleanText(withoutStack, 160);
  if (cleaned === null) return null;
  if (looksLikeJsonDump(cleaned)) return null;
  if (INTERNAL_METACOPY_RE.test(cleaned)) return null;
  if (SECRET_VALUE_RE.test(cleaned)) return null;
  return cleaned;
}

function resolveDiagnostic(
  status: ScreenCellStatus,
  rawCellStatus: unknown,
  outputRecord: Record<string, unknown> | undefined,
): {
  readonly note: string | null;
  readonly kind: ScreenCellDiagnosticKind | null;
  readonly isCustom: boolean;
} {
  const loweredCellStatus =
    typeof rawCellStatus === "string" ? rawCellStatus.trim().toLowerCase() : "";

  let kind: ScreenCellDiagnosticKind | null = null;
  if (loweredCellStatus === "deadline" || loweredCellStatus === "timeout") {
    kind = "deadline";
  } else if (loweredCellStatus === "resource_exhausted") {
    kind = "resource_exhausted";
  } else if (status === "blocked") {
    kind = "blocked";
  } else if (status === "failed") {
    kind = "failed";
  } else if (status === "cancelled") {
    kind = "cancelled";
  }

  if (kind === null) {
    return { note: null, kind: null, isCustom: false };
  }

  const customCandidates = [
    outputRecord?.error,
    outputRecord?.reason,
    outputRecord?.diagnostic,
    outputRecord?.failureMessage,
    outputRecord?.message,
  ];
  for (const candidate of customCandidates) {
    const safeNote = sanitizeScreenCellDiagnostic(candidate);
    if (safeNote !== null) {
      return { note: safeNote, kind, isCustom: true };
    }
  }

  return {
    note: DIAGNOSTIC_FALLBACKS[kind],
    kind,
    isCustom: false,
  };
}

/**
 * Parses a projected `screen_cell` dynamic tool turn item into a safe timeline card model.
 * Returns `null` for non-ScreenCell items so callers can delegate to other renderers.
 */
export function parseScreenCellEntry(
  item: OrchestrationV2ProjectedTurnItem["item"] | undefined,
  workLogStatus?: WorkLogToolLifecycleStatus,
): ScreenCellTimelineModel | null {
  if (item?.type !== "dynamic_tool" || typeof item.toolName !== "string") {
    return null;
  }
  const toolName = item.toolName.trim();
  if (!SCREEN_RUN_TOOL_RE.test(toolName)) {
    return null;
  }

  const inputRecord = unwrapInputRecord(item.input);
  const outputRecord = unwrapOutputRecord(item.output);
  const screenRunRecord = asRecord(outputRecord?.screenRun);
  const hasStructuredPayload =
    toolName.toLowerCase() === "screen_run" ||
    screenRunRecord !== undefined ||
    typeof outputRecord?.cellStatus === "string" ||
    Array.isArray(outputRecord?.images) ||
    typeof inputRecord?.action === "string" ||
    inputRecord?.kind === "screen_cell" ||
    outputRecord?.kind === "screen_cell";

  if (!hasStructuredPayload) {
    return null;
  }

  const action = normalizeScreenCellAction(inputRecord?.action ?? screenRunRecord?.action);
  const customTitle =
    sanitizeScreenCellTitle(item.title) ??
    sanitizeScreenCellTitle(inputRecord?.title) ??
    sanitizeScreenCellTitle(screenRunRecord?.title) ??
    sanitizeScreenCellTitle(outputRecord?.title);
  const title = customTitle ?? screenCellActionFallbackTitle(action);
  const usesActionFallbackTitle = customTitle === null;

  const target = extractTarget(inputRecord, outputRecord, screenRunRecord);
  const status = normalizeScreenCellStatus(
    screenRunRecord?.status ?? outputRecord?.cellStatus,
    item.status,
    workLogStatus,
  );
  const activityLabel = deriveActivityLabel(screenRunRecord, action, target.kind, status);

  const rawDurationMs = screenRunRecord?.durationMs ?? outputRecord?.durationMs;
  const durationMs =
    typeof rawDurationMs === "number" && Number.isFinite(rawDurationMs) && rawDurationMs > 0
      ? rawDurationMs
      : null;
  const durationLabel = formatScreenCellDuration(durationMs);

  const rawActionCount = screenRunRecord?.actionCount;
  const callsCount = Array.isArray(screenRunRecord?.calls) ? screenRunRecord.calls.length : 0;
  const actionCount =
    typeof rawActionCount === "number" && Number.isFinite(rawActionCount) && rawActionCount > 0
      ? Math.round(rawActionCount)
      : callsCount > 0
        ? callsCount
        : null;

  const images = extractScreenCellImages(outputRecord?.images);
  const diagnostic = resolveDiagnostic(
    status,
    screenRunRecord?.status ?? outputRecord?.cellStatus,
    outputRecord,
  );

  return {
    title,
    usesActionFallbackTitle,
    targetLabel: target.label,
    targetKind: target.kind,
    iconHash: target.iconHash,
    activityLabel,
    actionCount,
    action,
    status,
    durationMs,
    durationLabel,
    images,
    diagnosticNote: diagnostic.note,
    diagnosticKind: diagnostic.kind,
    diagnosticIsCustom: diagnostic.isCustom,
  };
}

/** Maps a parsed ScreenCell entry to the cohesive 3-Use surface icon family. */
export function screenCellSurfaceKind(
  model: Pick<ScreenCellTimelineModel, "targetKind" | "action">,
): "browser" | "computer" | "phone" {
  if (model.targetKind === "phone") return "phone";
  if (model.targetKind === "site" || model.targetKind === "browser") return "browser";
  if (model.targetKind === "app" || model.targetKind === "desktop" || model.action === "launch") {
    return "computer";
  }
  return "browser";
}

/** Formats a ScreenCell into one single-line primary label + compact tail metadata (zero duplication). */
export function formatScreenCellInlineRow(model: ScreenCellTimelineModel): {
  readonly primary: string;
  readonly meta: string | null;
} {
  const primary =
    model.targetLabel !== null && model.activityLabel !== null
      ? `${model.targetLabel} · ${model.activityLabel}`
      : model.targetLabel !== null
        ? model.usesActionFallbackTitle || model.title === model.targetLabel
          ? model.targetLabel
          : `${model.targetLabel} · ${model.title}`
        : model.activityLabel !== null
          ? model.activityLabel
          : model.title;

  const hideSubsecondRunningDuration =
    model.status === "running" && model.durationMs !== null && model.durationMs < 1000;
  const compactDuration =
    !hideSubsecondRunningDuration && model.durationLabel !== null
      ? model.durationLabel.replace(/\s+(ms|s)$/u, "$1")
      : null;

  const metaParts: string[] = [];
  if (model.actionCount !== null && model.actionCount > 0) {
    metaParts.push(model.actionCount === 1 ? "1 action" : `${model.actionCount} actions`);
  }
  if (compactDuration !== null) {
    metaParts.push(compactDuration);
  }
  if (model.status === "failed") metaParts.push("Failed");
  else if (model.status === "blocked") metaParts.push("Blocked");
  else if (model.status === "cancelled") metaParts.push("Cancelled");

  return {
    primary,
    meta: metaParts.length > 0 ? metaParts.join(" · ") : null,
  };
}

/**
 * Returns true while a ScreenCell is still running, so its live card stays visible on its own
 * (the row renders that card inline). Completed cells fold into their tool group like any other
 * call and show their screenshots only when the person expands the row.
 */
export function isRunningScreenCell(
  item: OrchestrationV2ProjectedTurnItem["item"] | undefined,
): boolean {
  if (item?.type !== "dynamic_tool") return false;
  return parseScreenCellEntry(item)?.status === "running";
}
