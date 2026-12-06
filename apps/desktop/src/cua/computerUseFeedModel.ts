// Pure parsing, target classification, state derivation, and macOS app activation helpers for ComputerUseHostFeed.
// No Electron imports: runs directly under `node --test`.
import { execFile } from "node:child_process";
import type { TrayComputerUse } from "../tray/trayMenuPayload.ts";
import {
  HIDDEN_MINI_HUD_STATE,
  type MiniHudPendingAction,
  type MiniHudPhase,
  type MiniHudState,
  type MiniHudTargetKind,
} from "./ComputerUseMiniHud.ts";

export const HUD_PAUSE_REASON = "Paused from Computer Use HUD";
export const HUD_TAKEOVER_REASON = "User took over from Computer Use HUD";
export const SCREEN_RESUME_SUMMARY = "Paused, you used the screen";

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
  readonly hasExplicitLabel: boolean;
  readonly pausedAtMs?: number;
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
  readonly targetKind: MiniHudTargetKind;
  readonly appName?: string;
  readonly tabId?: string;
  readonly summary?: string;
  readonly openedAtMs: number;
}

export interface ThreadCuaState {
  readonly cursors: Map<string, TrackedCursor>;
  readonly runningTools: Map<string, TrackedTool>;
  readonly openRequests: Map<string, TrackedRequest>;
  /** Most recently seen approved/requested desktop app names for this thread (newest last). */
  readonly knownApps: string[];
  /** Browser tab IDs observed via structured handoff requests for this thread. */
  readonly knownBrowserTabIds: Set<string>;
  appsQueried: boolean;
}

const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/iu;
const OPAQUE_DESKTOP_TARGET_PATTERN = /^(?:target_[0-9a-f]+|window:\d+)$/iu;

/**
 * Parses a 4-tuple JSON-array `runtimeTabId` string emitted by `AutomationPorts.ts` / `tabs.rs`,
 * e.g. `["goat2-local","thr_123",null,"<tabId>"]`, `["goat2-local","thr_123","epoch","<tabId>"]`,
 * or `["tab", ...]`. Returns the inner tab id (element 3) when valid, else undefined.
 */
function parseBrowserRuntimeTabTuple(trimmed: string): string | undefined {
  if (!trimmed.startsWith("[") || !trimmed.endsWith("]")) return undefined;
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return undefined;
  }
  if (!Array.isArray(parsed) || parsed.length !== 4) return undefined;
  const [part0, part1, part2, part3] = parsed;
  if (
    typeof part0 !== "string" ||
    part0.trim().length === 0 ||
    typeof part1 !== "string" ||
    part1.trim().length === 0 ||
    (part2 !== null && (typeof part2 !== "string" || part2.trim().length === 0)) ||
    typeof part3 !== "string" ||
    part3.trim().length === 0
  ) {
    return undefined;
  }
  return part3.trim();
}

/**
 * Returns true when a targetId belongs to a browser tab / page surface rather than a desktop app.
 * Real host browser tab cursors use 4-tuple JSON-array `runtimeTabId` strings (`AutomationPorts.ts:213`,
 * `tabs.rs:254`) or bare UUIDs, whereas desktop cursors use `target_<hex>` (`child.rs:1390`) or
 * `window:<id>` (`engine.rs:883`).
 */
export function isBrowserTabTargetId(
  targetId: string | null | undefined,
  knownBrowserTabIds?: ReadonlySet<string>,
): boolean {
  if (typeof targetId !== "string") return false;
  const trimmed = targetId.trim();
  if (trimmed.length === 0) return false;
  if (knownBrowserTabIds?.has(trimmed)) return true;
  if (UUID_PATTERN.test(trimmed)) return true;
  if (parseBrowserRuntimeTabTuple(trimmed) !== undefined) return true;
  const normalized = trimmed.toLowerCase();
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

/**
 * Matches the real `request.opened` wire shape emitted by `crates/goat2-host/src/cua/desk.rs:272-280,
 * 606-623, 966-976` when human mouse/keyboard input pauses computer use:
 * `requestId` starts with `"cua_"`, `kind === "approval"`, no `computerUseApp`, and
 * `summary === "Paused, you used the screen"`.
 */
export function isScreenResumeRequestOpened(line: Record<string, unknown>): boolean {
  if (line.type !== "request.opened") return false;
  if (typeof line.requestId !== "string" || !line.requestId.startsWith("cua_")) return false;
  if (line.kind !== "approval") return false;
  if (line.computerUseApp != null) return false;
  const summary = typeof line.summary === "string" ? line.summary.trim().toLowerCase() : "";
  return summary === SCREEN_RESUME_SUMMARY.toLowerCase();
}

/** Returns true when a `computer_use_state.reason` came from the Mini-HUD Pause / Take over action. */
export function isHudPauseReason(reason: unknown): reason is typeof HUD_PAUSE_REASON | typeof HUD_TAKEOVER_REASON {
  return reason === HUD_PAUSE_REASON || reason === HUD_TAKEOVER_REASON;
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

/**
 * Extracts a structured desktop app name ONLY from explicit `app:<Name>` or `desktop:<Name>` ids.
 * Never derives an app name from opaque host ids (`target_<hex>`, `window:<id>`, numeric ids, UUIDs).
 */
export function extractAppFromTargetId(targetId: string): string | undefined {
  const trimmed = targetId.trim();
  if (!trimmed || OPAQUE_DESKTOP_TARGET_PATTERN.test(trimmed) || isBrowserTabTargetId(trimmed)) {
    return undefined;
  }
  const colonIdx = trimmed.indexOf(":");
  if (colonIdx > 0 && colonIdx < trimmed.length - 1) {
    const prefix = trimmed.slice(0, colonIdx).toLowerCase();
    const rest = trimmed.slice(colonIdx + 1).trim();
    if (prefix === "app" || prefix === "desktop") {
      const head = rest.split(/[#:/]/u)[0]?.trim();
      if (!head || /^\d+$/u.test(head)) return undefined;
      return sanitizeDesktopAppName(head);
    }
  }
  return undefined;
}

export function extractTabIdFromTargetId(
  targetId: string,
  knownBrowserTabIds?: ReadonlySet<string>,
): string | undefined {
  const trimmed = targetId.trim();
  if (!trimmed) return undefined;
  if (knownBrowserTabIds?.has(trimmed) || UUID_PATTERN.test(trimmed)) return trimmed;
  const tupleTabId = parseBrowserRuntimeTabTuple(trimmed);
  if (tupleTabId !== undefined) return tupleTabId;
  const match = /^(?:tab|browser|page|webview)[:_-](.+)$/iu.exec(trimmed);
  return match?.[1]?.trim() || undefined;
}

export function parseCursorLabel(
  rawLabel: string | undefined,
  targetId: string,
  targetKind: MiniHudTargetKind,
  phase: MiniHudPhase,
  fallbackTitle: string,
  knownAppName?: string,
): {
  readonly targetLabel: string;
  readonly actionSummary: string;
  readonly targetAppName?: string;
  readonly hasExplicitLabel: boolean;
} {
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
  // Structured app identity from request.opened.computerUseApp or unambiguous list_computer_use_apps
  // ALWAYS wins over any targetId prefix; opaque target_* / window:* ids never become app names.
  const fromTargetId = targetKind === "desktop" ? extractAppFromTargetId(targetId) : undefined;
  const resolvedDesktopApp = targetKind === "desktop" ? (knownAppName ?? fromTargetId) : undefined;
  const label = typeof rawLabel === "string" ? cleanSingleLine(rawLabel, 96) : "";
  if (!label) {
    return {
      targetLabel:
        resolvedDesktopApp ??
        (cleanSingleLine(fallbackTitle, 32) || (targetKind === "browser" ? "Browser" : "Computer Use")),
      actionSummary: defaultAction,
      ...(resolvedDesktopApp !== undefined ? { targetAppName: resolvedDesktopApp } : {}),
      hasExplicitLabel: knownAppName !== undefined || fromTargetId !== undefined,
    };
  }

  const stripped = label.replace(/^GOAT\s*[·—-]\s*/iu, "").trim();
  const parts = stripped.split(/\s*·\s*/u).filter((p) => p.length > 0);
  if (parts.length >= 2) {
    const first = parts[0] ?? "";
    const rest = parts.slice(1).join(" · ");
    if (/^waiting for you$/iu.test(first)) {
      const resolvedApp = knownAppName ?? sanitizeDesktopAppName(rest) ?? fromTargetId;
      return {
        targetLabel: cleanSingleLine(rest, 32),
        actionSummary: "Waiting for you",
        ...(targetKind === "desktop" && resolvedApp !== undefined ? { targetAppName: resolvedApp } : {}),
        hasExplicitLabel: true,
      };
    }
    const resolvedApp =
      targetKind === "desktop" ? (knownAppName ?? sanitizeDesktopAppName(first) ?? fromTargetId) : undefined;
    return {
      targetLabel: cleanSingleLine(first, 32),
      actionSummary: cleanSingleLine(rest, 60),
      ...(resolvedApp !== undefined ? { targetAppName: resolvedApp } : {}),
      hasExplicitLabel: true,
    };
  }

  return {
    targetLabel:
      resolvedDesktopApp ??
      (cleanSingleLine(fallbackTitle, 32) || (targetKind === "browser" ? "Browser" : "Computer Use")),
    actionSummary: cleanSingleLine(stripped || defaultAction, 60),
    ...(resolvedDesktopApp !== undefined ? { targetAppName: resolvedDesktopApp } : {}),
    hasExplicitLabel: knownAppName !== undefined || fromTargetId !== undefined,
  };
}

export function classifyDynamicTool(
  item: Record<string, unknown>,
  fallbackTitle: string,
  nowMs: number,
  knownAppName?: string,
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
      sanitizeDesktopAppName(typeof inputRec?.appName === "string" ? inputRec.appName : undefined) ??
      knownAppName;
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
    if (source !== null && !targetsDesktop && !targetsBrowser) return null;
    // The host redacts goat_screen_run input to null on live TurnItem frames (turn_item.rs:483-505);
    // treat redacted screen_run items as active CUA without guessing a desktop app name until an
    // explicit desktop agent_cursor or request.opened.computerUseApp identifies the target.
    targetKind = targetsBrowser && !targetsDesktop ? "browser" : "desktop";
    if (targetsDesktop && source) {
      const appMatch = /\bscreen\.app\(\s*["']([^"']+)["']/u.exec(source);
      explicitApp = sanitizeDesktopAppName(appMatch?.[1]) ?? knownAppName;
    }
    const titleStr = typeof inputRec?.title === "string" ? inputRec.title.trim() : "";
    actionSummary = titleStr
      ? cleanSingleLine(titleStr, 60)
      : targetKind === "browser"
        ? "Operating browser tab"
        : "Running screen cell";
  } else if (normalized === "goat_call" && inputRec && typeof inputRec.path === "string") {
    const pathLower = inputRec.path.trim().toLowerCase();
    if (DESKTOP_CUA_TOOL_PREFIXES.some((prefix) => pathLower.startsWith(prefix))) {
      targetKind = "desktop";
      explicitApp = knownAppName;
      actionSummary = "Controlling app";
    } else if (SCREEN_RUN_TOOL_NAMES.has(pathLower)) {
      const source = extractScreenRunSource(inputRec.args ?? inputRec);
      if (source && /\bscreen\.app\b/iu.test(source)) {
        targetKind = "desktop";
        const appMatch = /\bscreen\.app\(\s*["']([^"']+)["']/u.exec(source);
        explicitApp = sanitizeDesktopAppName(appMatch?.[1]) ?? knownAppName;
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

export interface PauseHoldState {
  readonly targetKind: MiniHudTargetKind;
  readonly targetLabel: string;
  readonly targetAppName?: string;
  readonly targetTabId?: string;
  readonly threadId?: string;
  readonly reasonLabel: string;
  readonly pausedAtMs: number;
}

interface CandidateTarget {
  readonly priority: number;
  readonly updatedAtMs: number;
  readonly phase: MiniHudPhase;
  readonly targetKind: MiniHudTargetKind;
  readonly targetLabel: string;
  readonly actionSummary: string;
  readonly threadId?: string;
  readonly targetAppName?: string;
  readonly targetTabId?: string;
  readonly pausedAtMs?: number;
  readonly canResume: boolean;
}

export interface DeriveMiniHudStateInput {
  readonly stopped: boolean;
  readonly computerUseEnabled: boolean;
  readonly emergencyStopped: boolean;
  readonly pauseHold: PauseHoldState | null;
  readonly pendingAction: MiniHudPendingAction | undefined;
  readonly sessionStartedAtMs: number | null;
  readonly trayHint: TrayComputerUse | null;
  readonly cards: ReadonlyMap<string, TrackedCard>;
  readonly threads: ReadonlyMap<string, ThreadCuaState>;
  readonly nowMs: number;
}

export function findThreadAppName(thread: ThreadCuaState): string | undefined {
  const known = thread.knownApps.at(-1);
  if (known) return known;
  for (const cursor of thread.cursors.values()) {
    if (cursor.targetAppName) return cursor.targetAppName;
  }
  for (const tool of thread.runningTools.values()) {
    if (tool.targetAppName) return tool.targetAppName;
  }
  return undefined;
}

export function countActiveCuaThreads(
  cards: ReadonlyMap<string, TrackedCard>,
  threads: ReadonlyMap<string, ThreadCuaState>,
): number {
  let count = 0;
  for (const [threadId, thread] of threads) {
    const card = cards.get(threadId);
    if (card && !isCardLiveLocal(card)) continue;
    if (thread.cursors.size > 0 || thread.runningTools.size > 0 || thread.openRequests.size > 0) {
      count += 1;
    }
  }
  return count;
}

export function deriveMiniHudState(input: DeriveMiniHudStateInput): MiniHudState {
  if (input.stopped || !input.computerUseEnabled) {
    return HIDDEN_MINI_HUD_STATE;
  }

  if (input.emergencyStopped) {
    if (input.pauseHold !== null) {
      const startedAtMs = input.sessionStartedAtMs ?? input.pauseHold.pausedAtMs;
      return {
        visible: true,
        phase: "paused",
        targetKind: input.pauseHold.targetKind,
        targetLabel: input.pauseHold.targetLabel,
        actionSummary: input.pauseHold.reasonLabel,
        startedAtMs,
        pausedAtMs: input.pauseHold.pausedAtMs,
        activeCount: Math.max(1, countActiveCuaThreads(input.cards, input.threads)),
        ...(input.pauseHold.threadId !== undefined ? { threadId: input.pauseHold.threadId } : {}),
        ...(input.pauseHold.targetAppName !== undefined ? { targetAppName: input.pauseHold.targetAppName } : {}),
        ...(input.pauseHold.targetTabId !== undefined ? { targetTabId: input.pauseHold.targetTabId } : {}),
        canResume: true,
        ...(input.pendingAction !== undefined ? { pendingAction: input.pendingAction } : {}),
      };
    }
    return HIDDEN_MINI_HUD_STATE;
  }

  const candidates: CandidateTarget[] = [];
  const activeThreadIds = new Set<string>();

  for (const [threadId, thread] of input.threads) {
    const card = input.cards.get(threadId);
    if (card && !isCardLiveLocal(card)) continue;

    for (const req of thread.openRequests.values()) {
      if (req.isScreenResume) {
        activeThreadIds.add(threadId);
        const fallbackApp = findThreadAppName(thread);
        candidates.push({
          priority: 4,
          updatedAtMs: req.openedAtMs,
          phase: "paused",
          targetKind: "desktop",
          targetLabel: fallbackApp ?? (cleanSingleLine(card?.title ?? "", 32) || "Computer Use"),
          actionSummary: req.summary || SCREEN_RESUME_SUMMARY,
          threadId,
          ...(fallbackApp !== undefined ? { targetAppName: fallbackApp } : {}),
          pausedAtMs: req.openedAtMs,
          canResume: true,
        });
      } else if (req.appName) {
        activeThreadIds.add(threadId);
        candidates.push({
          priority: 4,
          updatedAtMs: req.openedAtMs,
          phase: "needs_you",
          targetKind: "desktop",
          targetLabel: req.appName,
          actionSummary: req.summary || "Waiting for approval",
          threadId,
          targetAppName: req.appName,
          canResume: false,
        });
      } else {
        activeThreadIds.add(threadId);
        const fallbackApp = req.targetKind === "desktop" ? findThreadAppName(thread) : undefined;
        candidates.push({
          priority: 4,
          updatedAtMs: req.openedAtMs,
          phase: "needs_you",
          targetKind: req.targetKind,
          targetLabel:
            fallbackApp ??
            (cleanSingleLine(card?.title ?? "", 32) || (req.targetKind === "browser" ? "Browser" : "Computer Use")),
          actionSummary: req.summary || "Waiting for you",
          threadId,
          ...(fallbackApp !== undefined ? { targetAppName: fallbackApp } : {}),
          ...(req.tabId !== undefined ? { targetTabId: req.tabId } : {}),
          canResume: false,
        });
      }
    }

    for (const cursor of thread.cursors.values()) {
      activeThreadIds.add(threadId);
      const priority =
        cursor.phase === "needs_you"
          ? 4
          : cursor.phase === "acting" || cursor.phase === "thinking"
            ? 3
            : 2;
      candidates.push({
        priority,
        updatedAtMs: cursor.updatedAtMs,
        phase: cursor.phase,
        targetKind: cursor.targetKind,
        targetLabel: cursor.targetLabel,
        actionSummary: cursor.actionSummary,
        threadId,
        ...(cursor.targetAppName !== undefined ? { targetAppName: cursor.targetAppName } : {}),
        ...(cursor.targetTabId !== undefined ? { targetTabId: cursor.targetTabId } : {}),
        ...(cursor.pausedAtMs !== undefined ? { pausedAtMs: cursor.pausedAtMs } : {}),
        canResume: cursor.phase === "paused",
      });
    }

    for (const tool of thread.runningTools.values()) {
      activeThreadIds.add(threadId);
      candidates.push({
        priority: 2,
        updatedAtMs: tool.startedAtMs,
        phase: "acting",
        targetKind: tool.targetKind,
        targetLabel: tool.targetLabel,
        actionSummary: tool.actionSummary,
        threadId,
        ...(tool.targetAppName !== undefined ? { targetAppName: tool.targetAppName } : {}),
        canResume: false,
      });
    }
  }

  if (candidates.length > 0) {
    candidates.sort((a, b) => b.priority - a.priority || b.updatedAtMs - a.updatedAtMs);
    const best = candidates[0] as CandidateTarget;
    const startedAtMs = input.sessionStartedAtMs ?? input.nowMs;
    return {
      visible: true,
      phase: best.phase,
      targetKind: best.targetKind,
      targetLabel: best.targetLabel,
      actionSummary: best.actionSummary,
      startedAtMs,
      ...(best.phase === "paused" ? { pausedAtMs: best.pausedAtMs ?? best.updatedAtMs } : {}),
      activeCount: Math.max(activeThreadIds.size, input.trayHint?.threadCount ?? 0),
      ...(best.threadId !== undefined ? { threadId: best.threadId } : {}),
      ...(best.targetAppName !== undefined ? { targetAppName: best.targetAppName } : {}),
      ...(best.targetTabId !== undefined ? { targetTabId: best.targetTabId } : {}),
      canResume: best.canResume,
      ...(input.pendingAction !== undefined ? { pendingAction: input.pendingAction } : {}),
    };
  }

  if (input.trayHint && input.trayHint.threadCount > 0) {
    const startedAtMs = input.sessionStartedAtMs ?? input.nowMs;
    const apps = input.trayHint.appCount ?? 0;
    return {
      visible: true,
      phase: "acting",
      targetKind: "desktop",
      targetLabel: "Computer Use",
      actionSummary: apps > 0 ? `${apps} ${apps === 1 ? "app" : "apps"} active` : "Active",
      startedAtMs,
      activeCount: input.trayHint.threadCount,
      canResume: false,
      ...(input.pendingAction !== undefined ? { pendingAction: input.pendingAction } : {}),
    };
  }

  return HIDDEN_MINI_HUD_STATE;
}
