// Pure parsing, target classification, and macOS app activation helpers for ComputerUseHostFeed.
// No Electron imports: runs directly under `node --test`.
import { execFile } from "node:child_process";
import type { MiniHudPhase, MiniHudTargetKind } from "./ComputerUseMiniHud.ts";

const DESKTOP_CUA_TOOL_PREFIXES = [
  "computer_use",
  "computer.",
  "goat_computer_use",
  "screen.app",
] as const;

const BROWSER_CUA_TOOL_PREFIXES = [
  "screen.tab",
  "preview_",
  "browser_",
] as const;

const SCREEN_RUN_TOOL_NAMES: ReadonlySet<string> = new Set([
  "screen_run",
  "goat_screen_run",
  "screen.run",
  "surface.screen_run",
]);

export interface TrackedCard {
  readonly id: string;
  readonly title: string;
  readonly status: string;
  readonly activeRunId: string | null;
  readonly archivedAt: string | null;
  readonly fenced: unknown;
  readonly isRemote: boolean;
  readonly updatedAt: string;
}

export interface TrackedCursor {
  readonly targetId: string;
  readonly targetKind: MiniHudTargetKind;
  readonly phase: MiniHudPhase;
  readonly targetLabel: string;
  readonly targetAppName?: string;
  readonly targetTabId?: string;
  readonly actionSummary: string;
  readonly updatedAtMs: number;
}

export interface TrackedTool {
  readonly itemId: string;
  readonly targetKind: MiniHudTargetKind;
  readonly targetLabel: string;
  readonly targetAppName?: string;
  readonly actionSummary: string;
  readonly startedAtMs: number;
}

export interface TrackedRequest {
  readonly requestId: string;
  readonly isScreenResume: boolean;
  readonly appName?: string;
  readonly title?: string;
}

export interface ThreadCuaState {
  readonly cursors: Map<string, TrackedCursor>;
  readonly runningTools: Map<string, TrackedTool>;
  readonly openRequests: Map<string, TrackedRequest>;
}

/** Returns true when a targetId belongs to a browser tab / page surface rather than a desktop app. */
export function isBrowserTabTargetId(targetId: string | null | undefined): boolean {
  if (typeof targetId !== "string") return false;
  const normalized = targetId.trim().toLowerCase();
  if (normalized.length === 0) return false;
  return (
    normalized === "tab" ||
    normalized.startsWith("tab:") ||
    normalized.startsWith("tab_") ||
    normalized.startsWith("tab-") ||
    normalized.startsWith("browser:") ||
    normalized.startsWith("browser_") ||
    normalized.startsWith("browser-") ||
    normalized.startsWith("page:") ||
    normalized.startsWith("webview:")
  );
}

/** Validates an OS application name before passing it to macOS `open -a` (no flags/control chars). */
export function sanitizeDesktopAppName(raw: string | undefined): string | undefined {
  if (typeof raw !== "string") return undefined;
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > 128) return undefined;
  if (trimmed.startsWith("-")) return undefined;
  if (/[\x00-\x1f\x7f]/u.test(trimmed)) return undefined;
  return trimmed;
}

/** Activates a desktop app on macOS without shell interpolation. */
export function activateDesktopApp(
  appName: string,
  platform: NodeJS.Platform = process.platform,
): Promise<void> {
  if (platform !== "darwin") return Promise.resolve();
  const clean = sanitizeDesktopAppName(appName);
  if (!clean) return Promise.resolve();
  return new Promise((resolve) => {
    execFile("open", ["-a", clean], { timeout: 3_000 }, () => resolve());
  });
}

function normalizeToolName(raw: string): string {
  let lower = raw.trim().toLowerCase();
  for (const prefix of ["mcp__goat__", "mcp_goat_", "goat.", "goat:"]) {
    if (lower.startsWith(prefix)) {
      lower = lower.slice(prefix.length);
      break;
    }
  }
  return lower;
}

export function asRecord(value: unknown): Record<string, unknown> | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  return value as Record<string, unknown>;
}

export function cleanSingleLine(value: string, maxChars = 72): string {
  const collapsed = value.replace(/\s+/gu, " ").trim();
  if (collapsed.length <= maxChars) return collapsed;
  return `${collapsed.slice(0, Math.max(1, maxChars - 1)).trimEnd()}…`;
}

function extractScreenRunSource(input: unknown): string | null {
  if (typeof input === "string") return input;
  const rec = asRecord(input);
  if (!rec) return null;
  if (typeof rec.code === "string") return rec.code;
  const nestedArgs = asRecord(rec.args);
  if (nestedArgs && typeof nestedArgs.code === "string") return nestedArgs.code;
  const nestedArguments = asRecord(rec.arguments);
  if (nestedArguments && typeof nestedArguments.code === "string") return nestedArguments.code;
  if (typeof rec.target === "string") return rec.target;
  return null;
}

export function extractAppFromTargetId(targetId: string): string | undefined {
  const trimmed = targetId.trim();
  if (!trimmed) return undefined;
  const colonIdx = trimmed.indexOf(":");
  if (colonIdx > 0 && colonIdx < trimmed.length - 1) {
    const prefix = trimmed.slice(0, colonIdx).toLowerCase();
    const rest = trimmed.slice(colonIdx + 1).trim();
    if (prefix === "app" || prefix === "window" || prefix === "desktop") {
      const head = rest.split(/[#:/]/u)[0]?.trim();
      return sanitizeDesktopAppName(head);
    }
  }
  if (!isBrowserTabTargetId(trimmed) && !/^[0-9a-f-]{16,}$/iu.test(trimmed)) {
    return sanitizeDesktopAppName(trimmed);
  }
  return undefined;
}

export function extractTabIdFromTargetId(targetId: string): string | undefined {
  const trimmed = targetId.trim();
  const match = /^(?:tab|browser|page|webview)[:_-](.+)$/iu.exec(trimmed);
  return match?.[1]?.trim() || undefined;
}

export function parseCursorLabel(
  rawLabel: string | undefined,
  targetId: string,
  targetKind: MiniHudTargetKind,
  phase: MiniHudPhase,
  fallbackTitle: string,
): { readonly targetLabel: string; readonly actionSummary: string; readonly targetAppName?: string } {
  const defaultAction =
    phase === "needs_you"
      ? "Waiting for you"
      : phase === "paused"
        ? "Paused"
        : phase === "thinking"
          ? "Thinking"
          : targetKind === "browser"
            ? "Controlling tab"
            : "Controlling app";
  const fromTargetId = targetKind === "desktop" ? extractAppFromTargetId(targetId) : undefined;
  const label = typeof rawLabel === "string" ? cleanSingleLine(rawLabel, 96) : "";
  if (!label) {
    return {
      targetLabel:
        fromTargetId ??
        (cleanSingleLine(fallbackTitle, 32) || (targetKind === "browser" ? "Browser" : "Computer Use")),
      actionSummary: defaultAction,
      ...(fromTargetId !== undefined ? { targetAppName: fromTargetId } : {}),
    };
  }

  const stripped = label.replace(/^GOAT\s*[·—-]\s*/iu, "").trim();
  const parts = stripped.split(/\s*·\s*/u).filter((p) => p.length > 0);
  if (parts.length >= 2) {
    const first = parts[0] ?? "";
    const rest = parts.slice(1).join(" · ");
    if (/^waiting for you$/iu.test(first)) {
      const resolvedApp = sanitizeDesktopAppName(rest) ?? fromTargetId;
      return {
        targetLabel: cleanSingleLine(rest, 32),
        actionSummary: "Waiting for you",
        ...(targetKind === "desktop" && resolvedApp !== undefined ? { targetAppName: resolvedApp } : {}),
      };
    }
    const resolvedApp =
      targetKind === "desktop" ? (sanitizeDesktopAppName(first) ?? fromTargetId) : undefined;
    return {
      targetLabel: cleanSingleLine(first, 32),
      actionSummary: cleanSingleLine(rest, 60),
      ...(resolvedApp !== undefined ? { targetAppName: resolvedApp } : {}),
    };
  }

  return {
    targetLabel:
      fromTargetId ??
      (cleanSingleLine(fallbackTitle, 32) || (targetKind === "browser" ? "Browser" : "Computer Use")),
    actionSummary: cleanSingleLine(stripped || defaultAction, 60),
    ...(fromTargetId !== undefined ? { targetAppName: fromTargetId } : {}),
  };
}

export function classifyDynamicTool(
  item: Record<string, unknown>,
  fallbackTitle: string,
  nowMs: number,
): TrackedTool | null {
  if (item.type !== "dynamic_tool" || typeof item.toolName !== "string") return null;
  const itemId = typeof item.id === "string" && item.id.length > 0 ? item.id : null;
  if (!itemId) return null;
  const rawName = item.toolName.trim();
  const lower = rawName.toLowerCase();
  const normalized = normalizeToolName(lower);

  let targetKind: MiniHudTargetKind | null = null;
  let explicitApp: string | undefined;
  let actionSummary = "Active";
  const inputRec = asRecord(item.input);

  if (DESKTOP_CUA_TOOL_PREFIXES.some((prefix) => lower.startsWith(prefix) || normalized.startsWith(prefix))) {
    targetKind = "desktop";
    explicitApp =
      sanitizeDesktopAppName(typeof inputRec?.app === "string" ? inputRec.app : undefined) ??
      sanitizeDesktopAppName(typeof inputRec?.appName === "string" ? inputRec.appName : undefined);
    actionSummary =
      typeof item.summary === "string" && item.summary.trim()
        ? cleanSingleLine(item.summary, 60)
        : "Controlling app";
  } else if (BROWSER_CUA_TOOL_PREFIXES.some((prefix) => lower.startsWith(prefix) || normalized.startsWith(prefix))) {
    targetKind = "browser";
    actionSummary =
      typeof item.summary === "string" && item.summary.trim()
        ? cleanSingleLine(item.summary, 60)
        : "Controlling tab";
  } else if (SCREEN_RUN_TOOL_NAMES.has(lower) || SCREEN_RUN_TOOL_NAMES.has(normalized)) {
    const source = extractScreenRunSource(item.input);
    const targetsDesktop = source !== null && /\bscreen\.app\b/iu.test(source);
    const targetsBrowser = source !== null && /\bscreen\.tab\b/iu.test(source);
    if (!targetsDesktop && !targetsBrowser) return null;
    targetKind = targetsDesktop ? "desktop" : "browser";
    if (targetsDesktop && source) {
      const appMatch = /\bscreen\.app\(\s*["']([^"']+)["']/u.exec(source);
      explicitApp = sanitizeDesktopAppName(appMatch?.[1]);
    }
    const titleStr = typeof inputRec?.title === "string" ? inputRec.title.trim() : "";
    actionSummary = titleStr
      ? cleanSingleLine(titleStr, 60)
      : targetsDesktop
        ? "Running screen cell"
        : "Operating browser tab";
  } else if (normalized === "goat_call" && inputRec && typeof inputRec.path === "string") {
    const pathLower = inputRec.path.trim().toLowerCase();
    if (DESKTOP_CUA_TOOL_PREFIXES.some((prefix) => pathLower.startsWith(prefix))) {
      targetKind = "desktop";
      actionSummary = "Controlling app";
    } else if (SCREEN_RUN_TOOL_NAMES.has(pathLower)) {
      const source = extractScreenRunSource(inputRec.args ?? inputRec);
      if (source && /\bscreen\.app\b/iu.test(source)) {
        targetKind = "desktop";
        const appMatch = /\bscreen\.app\(\s*["']([^"']+)["']/u.exec(source);
        explicitApp = sanitizeDesktopAppName(appMatch?.[1]);
        actionSummary = "Running screen cell";
      } else if (source && /\bscreen\.tab\b/iu.test(source)) {
        targetKind = "browser";
        actionSummary = "Operating browser tab";
      } else {
        return null;
      }
    } else {
      return null;
    }
  } else {
    return null;
  }

  return {
    itemId,
    targetKind,
    targetLabel:
      explicitApp ??
      (cleanSingleLine(fallbackTitle, 32) || (targetKind === "browser" ? "Browser" : "Computer Use")),
    ...(explicitApp !== undefined ? { targetAppName: explicitApp } : {}),
    actionSummary,
    startedAtMs: nowMs,
  };
}

export function mapCursorPhase(phase: unknown, needsYou: unknown): MiniHudPhase | null {
  if (phase === "hidden" || phase === "resting") return null;
  if (needsYou === true) return "needs_you";
  if (phase === "acting" || phase === "moving") return "acting";
  if (phase === "thinking") return "thinking";
  if (phase === "screen_locked" || phase === "private_paused" || phase === "yielded") return "paused";
  return null;
}

export function isCardLiveLocal(card: TrackedCard): boolean {
  return (
    !card.isRemote &&
    card.archivedAt === null &&
    card.fenced == null &&
    (card.activeRunId !== null || card.status === "running" || card.status === "needs_you")
  );
}
