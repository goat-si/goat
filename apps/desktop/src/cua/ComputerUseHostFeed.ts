// Main-process Computer Use state feed & direct host action client (Lane CM-4).
// Opens its own authenticated WebSocket to goat2-host so the floating Mini-HUD shows live
// desktop-app and browser-tab CUA activity and executes Pause / Resume / Take over / Stop
// directly against goat2-host EVEN when the main GOAT window is closed or hidden.
//
// No Electron imports: runs directly under `node --test`.
import { randomUUID } from "node:crypto";
import type { RelayConnectOptions, RelaySocket } from "../screen/ScreenRelay.ts";
import type { TrayComputerUse } from "../tray/trayMenuPayload.ts";
import {
  HIDDEN_MINI_HUD_STATE,
  type MiniHudPendingAction,
  type MiniHudState,
  type MiniHudTargetKind,
} from "./ComputerUseMiniHud.ts";
import {
  activateDesktopApp,
  asRecord,
  classifyDynamicTool,
  cleanSingleLine,
  deriveMiniHudState,
  extractTabIdFromTargetId,
  HUD_PAUSE_REASON,
  HUD_TAKEOVER_REASON,
  isBrowserTabTargetId,
  isCardLiveLocal,
  isHudPauseReason,
  isScreenResumeRequestOpened,
  mapCursorPhase,
  parseCursorLabel,
  sanitizeDesktopAppName,
  SCREEN_RESUME_SUMMARY,
  type PauseHoldState,
  type ThreadCuaState,
  type TrackedCard,
} from "./computerUseFeedModel.ts";

export {
  activateDesktopApp,
  HUD_PAUSE_REASON,
  HUD_TAKEOVER_REASON,
  isBrowserTabTargetId,
  isScreenResumeRequestOpened,
  sanitizeDesktopAppName,
  SCREEN_RESUME_SUMMARY,
};

const CARDS_SUB_ID = "cua-hud-cards";
const SETTINGS_SUB_ID = "cua-hud-settings";
const THREAD_SUB_PREFIX = "cua-hud-thread:";
const MAX_WATCHED_THREADS = 8;
const MAX_KNOWN_TARGETS = 128;
const COMMAND_TIMEOUT_MS = 8_000;
const DEFAULT_RETRY_MIN_MS = 500;
const DEFAULT_RETRY_MAX_MS = 10_000;

export interface ComputerUseHostTarget {
  readonly wsUrl: string;
  readonly token: string;
}

export interface BrowserTabFocusRequest {
  readonly threadId?: string;
  readonly tabId?: string;
}

export interface ComputerUseHostFeedDeps {
  readonly connect: (url: string, options?: RelayConnectOptions) => RelaySocket;
  readonly onState: (state: MiniHudState) => void;
  readonly focusTargetApp?: (appName: string) => void | Promise<void>;
  readonly focusBrowserTab?: (target: BrowserTabFocusRequest) => void | Promise<void>;
  readonly log?: (message: string) => void;
  readonly now?: () => number;
  readonly randomId?: () => string;
  readonly setTimer?: (run: () => void, ms: number) => unknown;
  readonly clearTimer?: (timer: unknown) => void;
  readonly retryMs?: { readonly min: number; readonly max: number };
}

interface CommandResponse {
  readonly ok: boolean;
  readonly value?: Record<string, unknown>;
}

interface PendingCommand {
  readonly resolve: (response: CommandResponse) => void;
  readonly timer: unknown;
}

/**
 * Main-process host WebSocket feed + direct CUA control dispatcher for ComputerUseMiniHud.
 * Operates completely independently of the main BrowserWindow lifecycle.
 */
export class ComputerUseHostFeed {
  private readonly connect: (url: string, options?: RelayConnectOptions) => RelaySocket;
  private readonly onState: (state: MiniHudState) => void;
  private readonly focusTargetApp: (appName: string) => void | Promise<void>;
  private readonly focusBrowserTab: (target: BrowserTabFocusRequest) => void | Promise<void>;
  private readonly log: (message: string) => void;
  private readonly now: () => number;
  private readonly randomId: () => string;
  private readonly setTimer: (run: () => void, ms: number) => unknown;
  private readonly clearTimer: (timer: unknown) => void;
  private readonly retryMinMs: number;
  private readonly retryMaxMs: number;

  private target: ComputerUseHostTarget | null = null;
  private socket: RelaySocket | null = null;
  private socketOpen = false;
  private reconnectTimer: unknown = undefined;
  private retryDelayMs: number;
  private stopped = false;

  private readonly cards = new Map<string, TrackedCard>();
  private readonly watchedSubs = new Map<string, string>();
  private readonly threads = new Map<string, ThreadCuaState>();
  private readonly pendingCommands = new Map<string, PendingCommand>();

  private computerUseEnabled = true;
  private emergencyStopped = false;
  private pauseHold: PauseHoldState | null = null;
  private pendingAction: MiniHudPendingAction | undefined;
  private trayHint: TrayComputerUse | null = null;
  private sessionStartedAtMs: number | null = null;
  private lastEmittedJson = "";
  private currentState: MiniHudState = HIDDEN_MINI_HUD_STATE;

  constructor(deps: ComputerUseHostFeedDeps) {
    this.connect = deps.connect;
    this.onState = deps.onState;
    this.focusTargetApp = deps.focusTargetApp ?? ((appName) => activateDesktopApp(appName));
    this.focusBrowserTab = deps.focusBrowserTab ?? (() => {});
    this.log = deps.log ?? (() => {});
    this.now = deps.now ?? (() => Date.now());
    this.randomId = deps.randomId ?? (() => randomUUID());
    this.setTimer = deps.setTimer ?? ((run, ms) => setTimeout(run, ms));
    this.clearTimer = deps.clearTimer ?? ((timer) => clearTimeout(timer as ReturnType<typeof setTimeout>));
    this.retryMinMs = deps.retryMs?.min ?? DEFAULT_RETRY_MIN_MS;
    this.retryMaxMs = deps.retryMs?.max ?? DEFAULT_RETRY_MAX_MS;
    this.retryDelayMs = this.retryMinMs;
  }

  getState(): MiniHudState {
    return this.currentState;
  }

  /** Connects or disconnects as HostSupervisor reports host readiness. */
  updateTarget(target: ComputerUseHostTarget | null): void {
    if (this.stopped) return;
    const same =
      this.target !== null &&
      target !== null &&
      this.target.wsUrl === target.wsUrl &&
      this.target.token === target.token;
    if (same) return;
    this.target = target;
    this.closeSocket();
    this.resetHostState();
    if (target) {
      this.retryDelayMs = this.retryMinMs;
      this.openSocket(target);
    } else {
      this.emitState();
    }
  }

  /**
   * Supplemental signal from the renderer tray menu feed (`TRAY_MENU`).
   * Used only as fallback when host thread subscriptions have not caught up yet;
   * clearing the tray hint (e.g. when the main window closes) never clears live host WS state.
   */
  updateTrayHint(hint: TrayComputerUse | null | undefined): void {
    if (this.stopped) return;
    this.trayHint = hint && hint.threadCount > 0 ? hint : null;
    this.emitState();
  }

  /** Cleanly closes the host WS connection and hides the HUD on app quit. */
  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    this.target = null;
    this.trayHint = null;
    this.closeSocket();
    this.resetHostState();
    this.emitState();
  }

  /** Pauses active CUA directly via goat2-host while keeping the HUD open in paused state. */
  async pause(): Promise<boolean> {
    if (this.stopped || !this.socketOpen) return false;
    const prev = this.currentState;
    const hold: PauseHoldState = {
      targetKind: prev.targetKind,
      targetLabel: prev.targetLabel || "Computer Use",
      ...(prev.targetAppName !== undefined ? { targetAppName: prev.targetAppName } : {}),
      ...(prev.targetTabId !== undefined ? { targetTabId: prev.targetTabId } : {}),
      ...(prev.threadId !== undefined ? { threadId: prev.threadId } : {}),
      reasonLabel: "Paused",
      pausedAtMs: this.now(),
    };
    this.pauseHold = hold;
    this.pendingAction = "pausing";
    this.emitState();

    const { ok } = await this.sendCommand({
      type: "stop_computer_use",
      reason: HUD_PAUSE_REASON,
    });
    if (!ok) {
      if (this.pauseHold === hold) this.pauseHold = null;
    } else {
      this.emergencyStopped = true;
    }
    this.pendingAction = undefined;
    this.emitState();
    return ok;
  }

  /**
   * Resumes paused CUA directly via goat2-host:
   * - Approves any open "Paused, you used the screen" (`cua_*`) requests via `resolve_request`.
   * - Resumes an active emergency stop / HUD pause hold via `resume_computer_use`.
   */
  async resume(): Promise<boolean> {
    if (this.stopped || !this.socketOpen) return false;
    this.pendingAction = "resuming";
    this.emitState();

    let anyAttempted = false;
    let allOk = true;

    for (const [threadId, thread] of this.threads) {
      for (const req of thread.openRequests.values()) {
        if (!req.isScreenResume) continue;
        anyAttempted = true;
        const { ok } = await this.sendCommand({
          type: "resolve_request",
          threadId,
          requestId: req.requestId,
          outcome: "accept",
        });
        if (ok) {
          thread.openRequests.delete(req.requestId);
        } else {
          allOk = false;
        }
      }
    }

    if (this.emergencyStopped || this.pauseHold !== null || !anyAttempted) {
      anyAttempted = true;
      const { ok } = await this.sendCommand({ type: "resume_computer_use" });
      if (ok) {
        this.emergencyStopped = false;
        this.pauseHold = null;
      } else {
        allOk = false;
      }
    }

    if (allOk) {
      this.pauseHold = null;
    }
    this.pendingAction = undefined;
    this.emitState();
    return anyAttempted && allOk;
  }

  /** Focuses the active target app/tab and immediately pauses CUA on goat2-host. */
  async takeOver(): Promise<boolean> {
    if (this.stopped || !this.socketOpen) return false;
    const prev = this.currentState;
    const hold: PauseHoldState = {
      targetKind: prev.targetKind,
      targetLabel: prev.targetLabel || "Computer Use",
      ...(prev.targetAppName !== undefined ? { targetAppName: prev.targetAppName } : {}),
      ...(prev.targetTabId !== undefined ? { targetTabId: prev.targetTabId } : {}),
      ...(prev.threadId !== undefined ? { threadId: prev.threadId } : {}),
      reasonLabel: "You took over",
      pausedAtMs: this.now(),
    };
    this.pauseHold = hold;
    this.pendingAction = "taking_over";
    this.emitState();

    const { ok } = await this.sendCommand({
      type: "stop_computer_use",
      reason: HUD_TAKEOVER_REASON,
    });
    if (!ok) {
      if (this.pauseHold === hold) this.pauseHold = null;
      this.pendingAction = undefined;
      this.emitState();
      return false;
    }
    this.emergencyStopped = true;

    try {
      if (hold.targetKind === "desktop" && hold.targetAppName) {
        await this.focusTargetApp(hold.targetAppName);
      } else if (hold.targetKind === "browser") {
        await this.focusBrowserTab({
          ...(hold.threadId !== undefined ? { threadId: hold.threadId } : {}),
          ...(hold.targetTabId !== undefined ? { tabId: hold.targetTabId } : {}),
        });
      }
    } catch (error) {
      this.log(`cua mini-hud take-over focus failed: ${String(error)}`);
    }

    this.pendingAction = undefined;
    this.emitState();
    return true;
  }

  /** Triggers immediate host-wide CUA emergency stop and hides the HUD. */
  async stopAll(reason = "Stopped from Computer Use HUD"): Promise<boolean> {
    if (this.stopped || !this.socketOpen) return false;
    this.pauseHold = null;
    this.pendingAction = "stopping";
    this.emitState();

    const { ok } = await this.sendCommand({
      type: "stop_computer_use",
      reason,
    });
    if (ok) {
      this.emergencyStopped = true;
      this.trayHint = null;
      for (const thread of this.threads.values()) {
        thread.cursors.clear();
        thread.runningTools.clear();
      }
    }
    this.pendingAction = undefined;
    this.emitState();
    return ok;
  }

  private openSocket(target: ComputerUseHostTarget): void {
    let sanitizedUrl: string;
    try {
      const parsed = new URL(target.wsUrl);
      parsed.searchParams.delete("token");
      parsed.hash = "";
      sanitizedUrl = parsed.toString();
    } catch {
      this.log("cua host feed: host address is not a valid URL");
      return;
    }
    const connectOptions: RelayConnectOptions | undefined =
      target.token.length > 0
        ? { headers: { Authorization: `Bearer ${target.token}` } }
        : undefined;
    let ws: RelaySocket;
    try {
      ws = this.connect(sanitizedUrl, connectOptions);
    } catch {
      this.log("cua host feed connect failed");
      this.scheduleReconnect();
      return;
    }
    this.socket = ws;
    this.socketOpen = false;

    ws.onopen = () => {
      if (this.socket !== ws || this.stopped) return;
      this.socketOpen = true;
      this.retryDelayMs = this.retryMinMs;
      this.sendRaw({ type: "subscribe_cards", subId: CARDS_SUB_ID });
      this.sendRaw({ type: "subscribe_settings", subId: SETTINGS_SUB_ID });
    };

    ws.onmessage = (event) => {
      if (this.socket !== ws || this.stopped) return;
      this.handleMessage(event.data);
    };

    ws.onerror = () => {
      // Close event handles reconnect cleanly without logging tokens.
    };

    ws.onclose = () => {
      if (this.socket !== ws) return;
      this.socket = null;
      this.socketOpen = false;
      this.failPendingCommands();
      this.resetHostState();
      this.emitState();
      if (!this.stopped && this.target !== null) {
        this.scheduleReconnect();
      }
    };
  }

  private closeSocket(): void {
    if (this.reconnectTimer !== undefined) {
      this.clearTimer(this.reconnectTimer);
      this.reconnectTimer = undefined;
    }
    this.failPendingCommands();
    const ws = this.socket;
    this.socket = null;
    this.socketOpen = false;
    if (ws) {
      ws.onopen = null;
      ws.onmessage = null;
      ws.onerror = null;
      ws.onclose = null;
      try {
        ws.close();
      } catch {
        // Ignore already-closed sockets.
      }
    }
  }

  private scheduleReconnect(): void {
    if (this.stopped || this.target === null || this.reconnectTimer !== undefined) return;
    const delay = this.retryDelayMs;
    this.retryDelayMs = Math.min(this.retryMaxMs, Math.max(this.retryMinMs, delay * 2));
    this.reconnectTimer = this.setTimer(() => {
      this.reconnectTimer = undefined;
      if (!this.stopped && this.target !== null && this.socket === null) {
        this.openSocket(this.target);
      }
    }, delay);
  }

  private resetHostState(): void {
    this.cards.clear();
    this.watchedSubs.clear();
    this.threads.clear();
    this.emergencyStopped = false;
    this.pauseHold = null;
    this.pendingAction = undefined;
  }

  private failPendingCommands(): void {
    for (const pending of this.pendingCommands.values()) {
      this.clearTimer(pending.timer);
      pending.resolve({ ok: false });
    }
    this.pendingCommands.clear();
  }

  private sendRaw(frame: Record<string, unknown>): boolean {
    if (!this.socket || !this.socketOpen) return false;
    try {
      this.socket.send(JSON.stringify(frame));
      return true;
    } catch {
      return false;
    }
  }

  private sendCommand(payload: Record<string, unknown>): Promise<CommandResponse> {
    if (!this.socket || !this.socketOpen) return Promise.resolve({ ok: false });
    const reqId = `cua-hud-${this.randomId()}`;
    const clientRequestId = this.randomId();
    return new Promise((resolve) => {
      const timer = this.setTimer(() => {
        if (this.pendingCommands.delete(reqId)) {
          resolve({ ok: false });
        }
      }, COMMAND_TIMEOUT_MS);
      this.pendingCommands.set(reqId, { resolve, timer });
      const sent = this.sendRaw({ ...payload, reqId, clientRequestId });
      if (!sent) {
        this.pendingCommands.delete(reqId);
        this.clearTimer(timer);
        resolve({ ok: false });
      }
    });
  }

  private handleMessage(rawData: unknown): void {
    if (typeof rawData !== "string") return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(rawData);
    } catch {
      return;
    }
    const frame = asRecord(parsed);
    if (!frame || typeof frame.type !== "string") return;

    switch (frame.type) {
      case "command_result":
        this.handleCommandResult(frame);
        return;
      case "error":
        this.handleErrorFrame(frame);
        return;
      case "computer_use_state":
        this.handleComputerUseState(frame);
        return;
      case "settings":
        this.handleSettingsFrame(frame);
        return;
      case "cards_reset":
        if (frame.subId === CARDS_SUB_ID) {
          this.cards.clear();
          this.reconcileThreadWatches();
          this.emitState();
        }
        return;
      case "card_changed":
        if (frame.subId === CARDS_SUB_ID) {
          this.handleCardChanged(frame.card);
        }
        return;
      case "card_removed":
        if (frame.subId === CARDS_SUB_ID && typeof frame.threadId === "string") {
          this.cards.delete(frame.threadId);
          this.reconcileThreadWatches();
          this.emitState();
        }
        return;
      case "cards_caught_up":
        if (frame.subId === CARDS_SUB_ID) {
          this.reconcileThreadWatches();
          this.emitState();
        }
        return;
      case "thread_reset":
        if (typeof frame.threadId === "string" && this.watchedSubs.get(frame.threadId) === frame.subId) {
          this.threads.delete(frame.threadId);
          this.emitState();
        }
        return;
      case "agent_cursor":
        this.handleAgentCursor(frame);
        return;
      case "item_started":
        this.handleItemStarted(frame);
        return;
      case "thread_event":
        this.handleThreadEvent(frame);
        return;
      default:
        return;
    }
  }

  private handleCommandResult(frame: Record<string, unknown>): void {
    if (typeof frame.reqId !== "string") return;
    const pending = this.pendingCommands.get(frame.reqId);
    if (!pending) return;
    this.pendingCommands.delete(frame.reqId);
    this.clearTimer(pending.timer);
    const value = asRecord(frame.value);
    pending.resolve({
      ok: frame.ok === true,
      ...(value !== null ? { value } : {}),
    });
  }

  private handleErrorFrame(frame: Record<string, unknown>): void {
    if (typeof frame.reqId !== "string") return;
    const pending = this.pendingCommands.get(frame.reqId);
    if (!pending) return;
    this.pendingCommands.delete(frame.reqId);
    this.clearTimer(pending.timer);
    pending.resolve({ ok: false });
  }

  private handleComputerUseState(frame: Record<string, unknown>): void {
    if (typeof frame.emergencyStopped !== "boolean") return;
    const nextStopped = frame.emergencyStopped;
    this.emergencyStopped = nextStopped;
    if (!nextStopped) {
      this.pauseHold = null;
    } else if (isHudPauseReason(frame.reason)) {
      // Rebuild or preserve the HUD pause hold from the host's persisted stop reason so Resume
      // remains available even after socket reconnects or initial connect on an already-paused host.
      const reasonLabel = frame.reason === HUD_TAKEOVER_REASON ? "You took over" : "Paused";
      const stoppedAtMs =
        typeof frame.stoppedAt === "number" && Number.isFinite(frame.stoppedAt)
          ? frame.stoppedAt
          : this.now();
      if (this.pauseHold === null) {
        const fallbackApp = this.findAnyKnownAppName();
        this.pauseHold = {
          targetKind: "desktop",
          targetLabel: fallbackApp ?? "Computer Use",
          ...(fallbackApp !== undefined ? { targetAppName: fallbackApp } : {}),
          reasonLabel,
          pausedAtMs: stoppedAtMs,
        };
      }
    } else {
      // External emergency stop (physical Esc or tray Stop): ALWAYS clear any HUD pause hold and
      // cached cursors/tools so the HUD hides immediately even if it was previously paused.
      this.pauseHold = null;
      this.trayHint = null;
      for (const thread of this.threads.values()) {
        thread.cursors.clear();
        thread.runningTools.clear();
      }
    }
    this.emitState();
  }

  private handleSettingsFrame(frame: Record<string, unknown>): void {
    if (frame.subId !== SETTINGS_SUB_ID) return;
    const settings = asRecord(frame.settings);
    if (!settings) return;
    if (typeof settings.computerUseEnabled === "boolean") {
      this.computerUseEnabled = settings.computerUseEnabled;
      this.reconcileThreadWatches();
      this.emitState();
    }
  }

  private handleCardChanged(rawCard: unknown): void {
    const card = asRecord(rawCard);
    if (!card || typeof card.id !== "string") return;
    const tracked: TrackedCard = {
      id: card.id,
      title: typeof card.title === "string" ? card.title : "",
      status: typeof card.status === "string" ? card.status : "",
      activeRunId: typeof card.activeRunId === "string" && card.activeRunId.length > 0 ? card.activeRunId : null,
      archivedAt: typeof card.archivedAt === "string" ? card.archivedAt : null,
      fenced: card.fenced ?? null,
      isRemote: card.machine != null,
      updatedAt: typeof card.updatedAt === "string" ? card.updatedAt : "",
    };
    const previous = this.cards.get(tracked.id);
    this.cards.set(tracked.id, tracked);
    if (!previous || isCardLiveLocal(previous) !== isCardLiveLocal(tracked) || previous.updatedAt !== tracked.updatedAt) {
      this.reconcileThreadWatches();
    }
    this.emitState();
  }

  private reconcileThreadWatches(): void {
    const liveCards = (this.computerUseEnabled ? [...this.cards.values()] : [])
      .filter(isCardLiveLocal)
      .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt) || b.id.localeCompare(a.id))
      .slice(0, MAX_WATCHED_THREADS);
    const desiredIds = new Set(liveCards.map((card) => card.id));

    for (const [threadId, subId] of [...this.watchedSubs.entries()]) {
      if (!desiredIds.has(threadId)) {
        this.watchedSubs.delete(threadId);
        this.threads.delete(threadId);
        this.sendRaw({ type: "unsubscribe", subId });
      }
    }

    for (const card of liveCards) {
      if (!this.watchedSubs.has(card.id)) {
        const subId = `${THREAD_SUB_PREFIX}${card.id}`;
        this.watchedSubs.set(card.id, subId);
        this.sendRaw({ type: "subscribe_thread", subId, threadId: card.id });
      }
    }
  }

  private ensureThreadState(threadId: string): ThreadCuaState {
    let state = this.threads.get(threadId);
    if (!state) {
      state = {
        cursors: new Map(),
        runningTools: new Map(),
        openRequests: new Map(),
        knownApps: [],
        knownBrowserTabIds: new Set(),
        appsQueried: false,
      };
      this.threads.set(threadId, state);
    }
    return state;
  }

  private recordKnownApp(thread: ThreadCuaState, appName: string): void {
    const idx = thread.knownApps.indexOf(appName);
    if (idx !== -1) thread.knownApps.splice(idx, 1);
    thread.knownApps.push(appName);
    while (thread.knownApps.length > MAX_KNOWN_TARGETS) {
      const index = thread.knownApps.findIndex((name) => name !== appName &&
        ![...thread.cursors.values()].some((cursor) => cursor.targetAppName === name) &&
        ![...thread.runningTools.values()].some((tool) => tool.targetAppName === name) &&
        ![...thread.openRequests.values()].some((request) => request.appName === name));
      thread.knownApps.splice(index < 0 ? 0 : index, 1);
    }
    this.backfillThreadTargets(thread, appName);
  }

  private backfillThreadTargets(thread: ThreadCuaState, appName: string): void {
    for (const [targetId, cursor] of thread.cursors) {
      if (cursor.targetKind === "desktop" && !cursor.targetAppName && !cursor.hasExplicitLabel) {
        thread.cursors.set(targetId, {
          ...cursor,
          targetLabel: cleanSingleLine(appName, 32),
          targetAppName: appName,
        });
      }
    }
    for (const [itemId, tool] of thread.runningTools) {
      if (tool.targetKind === "desktop" && !tool.targetAppName) {
        thread.runningTools.set(itemId, {
          ...tool,
          targetLabel: cleanSingleLine(appName, 32),
          targetAppName: appName,
        });
      }
    }
  }

  private maybeQueryThreadApps(threadId: string, thread: ThreadCuaState): void {
    if (thread.appsQueried || thread.knownApps.length > 0 || !this.socketOpen) return;
    thread.appsQueried = true;
    void this.sendCommand({
      type: "list_computer_use_apps",
      threadId,
    }).then(({ ok, value }) => {
      if (!ok || !value || this.stopped) return;
      const current = this.threads.get(threadId);
      if (!current) return;
      const cuApps = asRecord(value.computerUseApps);
      const list = Array.isArray(cuApps?.apps) ? cuApps.apps : [];
      // Only backfill from list_computer_use_apps when the thread has a single unambiguous
      // always-allowed app (and no request.opened already gave us a more specific app). Multiple
      // alphabetically sorted grants do not identify which app is currently active.
      if (current.knownApps.length > 0 || list.length !== 1) return;
      const rec = asRecord(list[0]);
      const app = sanitizeDesktopAppName(typeof rec?.app === "string" ? rec.app : undefined);
      if (app) {
        this.recordKnownApp(current, app);
        this.emitState();
      }
    });
  }

  private handleAgentCursor(frame: Record<string, unknown>): void {
    if (frame.machine != null || typeof frame.threadId !== "string") return;
    if (this.watchedSubs.get(frame.threadId) !== frame.subId) return;
    const snapshot = asRecord(frame.snapshot);
    const identity = asRecord(snapshot?.identity);
    const targetId = typeof identity?.targetId === "string" ? identity.targetId.trim() : "";
    if (!snapshot || !targetId) return;

    const thread = this.ensureThreadState(frame.threadId);
    const mappedPhase = mapCursorPhase(snapshot.phase, snapshot.needsYou);
    if (mappedPhase === null) {
      thread.cursors.delete(targetId);
      this.emitState();
      return;
    }

    const targetKind: MiniHudTargetKind = isBrowserTabTargetId(targetId, thread.knownBrowserTabIds)
      ? "browser"
      : "desktop";
    const cardTitle = this.cards.get(frame.threadId)?.title ?? "";
    const knownApp = targetKind === "desktop" ? thread.knownApps.at(-1) : undefined;
    const parsedLabel = parseCursorLabel(
      typeof snapshot.label === "string" ? snapshot.label : undefined,
      targetId,
      targetKind,
      mappedPhase,
      cardTitle,
      knownApp,
    );
    const targetTabId =
      targetKind === "browser" ? extractTabIdFromTargetId(targetId, thread.knownBrowserTabIds) : undefined;
    const prevCursor = thread.cursors.get(targetId);
    const nowMs = this.now();
    const pausedAtMs =
      mappedPhase === "paused"
        ? (prevCursor?.phase === "paused" && prevCursor.pausedAtMs !== undefined ? prevCursor.pausedAtMs : nowMs)
        : undefined;
    thread.cursors.set(targetId, {
      targetId,
      targetKind,
      phase: mappedPhase,
      targetLabel: parsedLabel.targetLabel,
      ...(parsedLabel.targetAppName !== undefined ? { targetAppName: parsedLabel.targetAppName } : {}),
      ...(targetTabId !== undefined ? { targetTabId } : {}),
      actionSummary: parsedLabel.actionSummary,
      hasExplicitLabel: parsedLabel.hasExplicitLabel,
      ...(pausedAtMs !== undefined ? { pausedAtMs } : {}),
      updatedAtMs: nowMs,
    });
    if (targetKind === "desktop" && !parsedLabel.targetAppName) {
      this.maybeQueryThreadApps(frame.threadId, thread);
    }
    this.emitState();
  }

  private handleItemStarted(frame: Record<string, unknown>): void {
    if (frame.machine != null || typeof frame.threadId !== "string") return;
    if (this.watchedSubs.get(frame.threadId) !== frame.subId) return;
    const item = asRecord(frame.item);
    if (!item) return;
    const thread = this.ensureThreadState(frame.threadId);
    const tool = classifyDynamicTool(
      item,
      this.cards.get(frame.threadId)?.title ?? "",
      this.now(),
      thread.knownApps.at(-1),
    );
    if (!tool) return;
    thread.runningTools.set(tool.itemId, tool);
    // Only backfill desktop app grants for explicitly desktop tools (not redacted input:null
    // screen_run cells, which may target browser tabs); desktop agent_cursor handles those.
    if (tool.targetKind === "desktop" && !tool.targetAppName && item.input != null) {
      this.maybeQueryThreadApps(frame.threadId, thread);
    }
    this.emitState();
  }

  private handleThreadEvent(frame: Record<string, unknown>): void {
    if (frame.machine != null || typeof frame.threadId !== "string") return;
    if (this.watchedSubs.get(frame.threadId) !== frame.subId) return;
    const line = asRecord(frame.line);
    if (!line || typeof line.type !== "string") return;

    const thread = this.ensureThreadState(frame.threadId);

    if (line.type === "item.completed") {
      const item = asRecord(line.item);
      const itemId =
        (typeof line.itemId === "string" ? line.itemId : undefined) ??
        (typeof item?.id === "string" ? item.id : undefined);
      if (itemId && thread.runningTools.delete(itemId)) {
        this.emitState();
      }
      return;
    }

    if (line.type === "run.finished") {
      if (thread.cursors.size > 0 || thread.runningTools.size > 0) {
        thread.cursors.clear();
        thread.runningTools.clear();
        this.emitState();
      }
      return;
    }

    if (line.type === "request.opened" && typeof line.requestId === "string") {
      const summary = typeof line.summary === "string" ? cleanSingleLine(line.summary, 60) : undefined;
      const openedAtMs = this.now();
      if (isScreenResumeRequestOpened(line)) {
        thread.openRequests.set(line.requestId, {
          requestId: line.requestId,
          isScreenResume: true,
          targetKind: "desktop",
          ...(summary !== undefined ? { summary } : {}),
          openedAtMs,
        });
        this.emitState();
        return;
      }

      const cuApp = asRecord(line.computerUseApp);
      const appName = sanitizeDesktopAppName(typeof cuApp?.app === "string" ? cuApp.app : undefined);
      if (appName !== undefined) {
        this.recordKnownApp(thread, appName);
        thread.openRequests.set(line.requestId, {
          requestId: line.requestId,
          isScreenResume: false,
          targetKind: "desktop",
          appName,
          ...(summary !== undefined ? { summary } : {}),
          openedAtMs,
        });
        this.emitState();
        return;
      }

      const handoff = asRecord(line.handoff);
      const target = asRecord(handoff?.target);
      if (line.kind === "handoff" && target && (target.kind === "browser" || target.kind === "desktop")) {
        const handoffTitle = typeof handoff?.title === "string" ? cleanSingleLine(handoff.title, 60) : summary;
        const tabId = typeof target.tabId === "string" ? target.tabId.trim() || undefined : undefined;
        if (target.kind === "browser" && tabId) {
          thread.knownBrowserTabIds.delete(tabId);
          thread.knownBrowserTabIds.add(tabId);
          for (const old of thread.knownBrowserTabIds) {
            if (thread.knownBrowserTabIds.size <= MAX_KNOWN_TARGETS) break;
            if (old !== tabId && ![...thread.cursors.values()].some((cursor) => cursor.targetTabId === old) &&
              ![...thread.openRequests.values()].some((request) => request.tabId === old)) thread.knownBrowserTabIds.delete(old);
          }
          while (thread.knownBrowserTabIds.size > MAX_KNOWN_TARGETS) {
            const oldest = thread.knownBrowserTabIds.values().next().value;
            if (oldest === undefined) break;
            thread.knownBrowserTabIds.delete(oldest);
          }
        }
        thread.openRequests.set(line.requestId, {
          requestId: line.requestId,
          isScreenResume: false,
          targetKind: target.kind,
          ...(tabId !== undefined ? { tabId } : {}),
          ...(handoffTitle !== undefined ? { summary: handoffTitle } : {}),
          openedAtMs,
        });
        this.emitState();
      }
      return;
    }

    if (line.type === "request.resolved" && typeof line.requestId === "string") {
      if (thread.openRequests.delete(line.requestId)) {
        this.emitState();
      }
    }
  }

  private findAnyKnownAppName(): string | undefined {
    for (const thread of this.threads.values()) {
      const app = thread.knownApps.at(-1);
      if (app) return app;
    }
    return undefined;
  }

  private emitState(): void {
    const next = deriveMiniHudState({
      stopped: this.stopped,
      computerUseEnabled: this.computerUseEnabled,
      emergencyStopped: this.emergencyStopped,
      pauseHold: this.pauseHold,
      pendingAction: this.pendingAction,
      sessionStartedAtMs: this.sessionStartedAtMs,
      trayHint: this.trayHint,
      cards: this.cards,
      threads: this.threads,
      nowMs: this.now(),
    });
    if (next.visible) {
      if (this.sessionStartedAtMs === null) {
        this.sessionStartedAtMs = next.startedAtMs;
      }
    } else {
      this.sessionStartedAtMs = null;
    }
    const serialized = JSON.stringify(next);
    if (serialized === this.lastEmittedJson) return;
    this.lastEmittedJson = serialized;
    this.currentState = next;
    this.onState(next);
  }
}
