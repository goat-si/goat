// Main-process Computer Use state feed & direct host action client (Lane CM-4).
// Opens its own authenticated WebSocket to goat2-host so the floating Mini-HUD shows live
// desktop-app and browser-tab CUA activity and executes Pause / Resume / Take over / Stop
// directly against goat2-host EVEN when the main GOAT window is closed or hidden.
//
// No Electron imports: runs directly under `node --test`.
import { randomUUID } from "node:crypto";
import type { RelaySocket } from "../screen/ScreenRelay.ts";
import type { TrayComputerUse } from "../tray/trayMenuPayload.ts";
import {
  HIDDEN_MINI_HUD_STATE,
  type MiniHudPendingAction,
  type MiniHudPhase,
  type MiniHudState,
  type MiniHudTargetKind,
} from "./ComputerUseMiniHud.ts";
import {
  activateDesktopApp,
  asRecord,
  classifyDynamicTool,
  cleanSingleLine,
  extractTabIdFromTargetId,
  isBrowserTabTargetId,
  isCardLiveLocal,
  mapCursorPhase,
  parseCursorLabel,
  sanitizeDesktopAppName,
  type ThreadCuaState,
  type TrackedCard,
} from "./computerUseFeedModel.ts";

export { activateDesktopApp, isBrowserTabTargetId, sanitizeDesktopAppName };

const CARDS_SUB_ID = "cua-hud-cards";
const SETTINGS_SUB_ID = "cua-hud-settings";
const THREAD_SUB_PREFIX = "cua-hud-thread:";
const MAX_WATCHED_THREADS = 8;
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
  readonly connect: (url: string) => RelaySocket;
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

interface PauseHold {
  readonly targetKind: MiniHudTargetKind;
  readonly targetLabel: string;
  readonly targetAppName?: string;
  readonly targetTabId?: string;
  readonly threadId?: string;
  readonly reasonLabel: string;
  readonly pausedAtMs: number;
}

interface PendingCommand {
  readonly resolve: (ok: boolean) => void;
  readonly timer: unknown;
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
  readonly canResume: boolean;
}

/**
 * Main-process host WebSocket feed + direct CUA control dispatcher for ComputerUseMiniHud.
 * Operates completely independently of the main BrowserWindow lifecycle.
 */
export class ComputerUseHostFeed {
  private readonly connect: (url: string) => RelaySocket;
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
  private readonly watchedSubs = new Map<string, string>(); // threadId -> subId
  private readonly threads = new Map<string, ThreadCuaState>();
  private readonly pendingCommands = new Map<string, PendingCommand>();

  private cardsCaughtUp = false;
  private computerUseEnabled = true;
  private emergencyStopped = false;
  private pauseHold: PauseHold | null = null;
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
    const hold: PauseHold = {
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

    const ok = await this.sendCommand({
      type: "stop_computer_use",
      reason: "Paused from Computer Use HUD",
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

  /** Resumes paused CUA directly via goat2-host (emergency stop and/or open screen_resume requests). */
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
        const ok = await this.sendCommand({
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
      const ok = await this.sendCommand({ type: "resume_computer_use" });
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
    const hold: PauseHold = {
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

    const ok = await this.sendCommand({
      type: "stop_computer_use",
      reason: "User took over from Computer Use HUD",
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

    const ok = await this.sendCommand({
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
    const separator = target.wsUrl.includes("?") ? "&" : "?";
    const url = `${target.wsUrl}${separator}token=${encodeURIComponent(target.token)}`;
    let ws: RelaySocket;
    try {
      ws = this.connect(url);
    } catch (error) {
      this.log(`cua host feed connect failed: ${String(error)}`);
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
    this.cardsCaughtUp = false;
    this.emergencyStopped = false;
    this.pauseHold = null;
    this.pendingAction = undefined;
  }

  private failPendingCommands(): void {
    for (const pending of this.pendingCommands.values()) {
      this.clearTimer(pending.timer);
      pending.resolve(false);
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

  private sendCommand(payload: Record<string, unknown>): Promise<boolean> {
    if (!this.socket || !this.socketOpen) return Promise.resolve(false);
    const reqId = `cua-hud-${this.randomId()}`;
    const clientRequestId = this.randomId();
    return new Promise((resolve) => {
      const timer = this.setTimer(() => {
        if (this.pendingCommands.delete(reqId)) {
          resolve(false);
        }
      }, COMMAND_TIMEOUT_MS);
      this.pendingCommands.set(reqId, { resolve, timer });
      const sent = this.sendRaw({ ...payload, reqId, clientRequestId });
      if (!sent) {
        this.pendingCommands.delete(reqId);
        this.clearTimer(timer);
        resolve(false);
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
          this.cardsCaughtUp = false;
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
          this.cardsCaughtUp = true;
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
    pending.resolve(frame.ok === true);
  }

  private handleErrorFrame(frame: Record<string, unknown>): void {
    if (typeof frame.reqId !== "string") return;
    const pending = this.pendingCommands.get(frame.reqId);
    if (!pending) return;
    this.pendingCommands.delete(frame.reqId);
    this.clearTimer(pending.timer);
    pending.resolve(false);
  }

  private handleComputerUseState(frame: Record<string, unknown>): void {
    if (typeof frame.emergencyStopped !== "boolean") return;
    const nextStopped = frame.emergencyStopped;
    this.emergencyStopped = nextStopped;
    if (!nextStopped) {
      this.pauseHold = null;
    } else if (this.pauseHold === null) {
      // External emergency stop (physical Esc or tray Stop): drop any cached cursors/tools immediately.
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
    this.cards.set(tracked.id, tracked);
    this.reconcileThreadWatches();
    this.emitState();
  }

  private reconcileThreadWatches(): void {
    const liveCards = [...this.cards.values()]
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

    if (this.cardsCaughtUp && liveCards.length === 0 && this.pauseHold !== null) {
      this.pauseHold = null;
    }
  }

  private ensureThreadState(threadId: string): ThreadCuaState {
    let state = this.threads.get(threadId);
    if (!state) {
      state = {
        cursors: new Map(),
        runningTools: new Map(),
        openRequests: new Map(),
      };
      this.threads.set(threadId, state);
    }
    return state;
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

    const targetKind: MiniHudTargetKind = isBrowserTabTargetId(targetId) ? "browser" : "desktop";
    const cardTitle = this.cards.get(frame.threadId)?.title ?? "";
    const parsedLabel = parseCursorLabel(
      typeof snapshot.label === "string" ? snapshot.label : undefined,
      targetId,
      targetKind,
      mappedPhase,
      cardTitle,
    );
    const targetTabId = targetKind === "browser" ? extractTabIdFromTargetId(targetId) : undefined;
    thread.cursors.set(targetId, {
      targetId,
      targetKind,
      phase: mappedPhase,
      targetLabel: parsedLabel.targetLabel,
      ...(parsedLabel.targetAppName !== undefined ? { targetAppName: parsedLabel.targetAppName } : {}),
      ...(targetTabId !== undefined ? { targetTabId } : {}),
      actionSummary: parsedLabel.actionSummary,
      updatedAtMs: this.now(),
    });
    this.emitState();
  }

  private handleItemStarted(frame: Record<string, unknown>): void {
    if (frame.machine != null || typeof frame.threadId !== "string") return;
    if (this.watchedSubs.get(frame.threadId) !== frame.subId) return;
    const item = asRecord(frame.item);
    if (!item) return;
    const tool = classifyDynamicTool(item, this.cards.get(frame.threadId)?.title ?? "", this.now());
    if (!tool) return;
    this.ensureThreadState(frame.threadId).runningTools.set(tool.itemId, tool);
    this.emitState();
  }

  private handleThreadEvent(frame: Record<string, unknown>): void {
    if (frame.machine != null || typeof frame.threadId !== "string") return;
    if (this.watchedSubs.get(frame.threadId) !== frame.subId) return;
    const line = asRecord(frame.line);
    if (!line || typeof line.type !== "string") return;

    const thread = this.ensureThreadState(frame.threadId);
    if (line.type === "item.started") {
      const item = asRecord(line.item);
      if (item) {
        const tool = classifyDynamicTool(item, this.cards.get(frame.threadId)?.title ?? "", this.now());
        if (tool) {
          thread.runningTools.set(tool.itemId, tool);
          this.emitState();
        }
      }
      return;
    }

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

    if (
      line.type === "run.completed" ||
      line.type === "run.failed" ||
      line.type === "run.cancelled" ||
      line.type === "run.interrupted"
    ) {
      if (thread.cursors.size > 0 || thread.runningTools.size > 0) {
        thread.cursors.clear();
        thread.runningTools.clear();
        this.emitState();
      }
      return;
    }

    if (line.type === "request.opened" && typeof line.requestId === "string") {
      const cuApp = asRecord(line.computerUseApp);
      const appName = sanitizeDesktopAppName(typeof cuApp?.app === "string" ? cuApp.app : undefined);
      const toolName = typeof line.toolName === "string" ? line.toolName : "";
      const title = typeof line.title === "string" ? line.title : undefined;
      const isScreenResume = toolName === "cua.screen_resume";
      if (isScreenResume || appName !== undefined) {
        thread.openRequests.set(line.requestId, {
          requestId: line.requestId,
          isScreenResume,
          ...(appName !== undefined ? { appName } : {}),
          ...(title !== undefined ? { title } : {}),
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

  private deriveState(): MiniHudState {
    if (this.stopped || !this.computerUseEnabled) {
      return HIDDEN_MINI_HUD_STATE;
    }

    if (this.emergencyStopped) {
      if (this.pauseHold !== null) {
        const startedAtMs = this.sessionStartedAtMs ?? this.pauseHold.pausedAtMs;
        return {
          visible: true,
          phase: "paused",
          targetKind: this.pauseHold.targetKind,
          targetLabel: this.pauseHold.targetLabel,
          actionSummary: this.pauseHold.reasonLabel,
          startedAtMs,
          pausedAtMs: this.pauseHold.pausedAtMs,
          activeCount: Math.max(1, this.watchedSubs.size),
          ...(this.pauseHold.threadId !== undefined ? { threadId: this.pauseHold.threadId } : {}),
          ...(this.pauseHold.targetAppName !== undefined ? { targetAppName: this.pauseHold.targetAppName } : {}),
          ...(this.pauseHold.targetTabId !== undefined ? { targetTabId: this.pauseHold.targetTabId } : {}),
          canResume: true,
          ...(this.pendingAction !== undefined ? { pendingAction: this.pendingAction } : {}),
        };
      }
      return HIDDEN_MINI_HUD_STATE;
    }

    const candidates: CandidateTarget[] = [];
    const activeThreadIds = new Set<string>();

    for (const [threadId, thread] of this.threads) {
      const card = this.cards.get(threadId);
      if (card && !isCardLiveLocal(card)) continue;

      for (const req of thread.openRequests.values()) {
        if (req.isScreenResume) {
          activeThreadIds.add(threadId);
          const fallbackApp = req.appName ?? this.findThreadAppName(thread);
          candidates.push({
            priority: 4,
            updatedAtMs: this.now(),
            phase: "paused",
            targetKind: "desktop",
            targetLabel: fallbackApp ?? (cleanSingleLine(card?.title ?? "", 32) || "Computer Use"),
            actionSummary: "Paused for your input",
            threadId,
            ...(fallbackApp !== undefined ? { targetAppName: fallbackApp } : {}),
            canResume: true,
          });
        } else if (req.appName) {
          activeThreadIds.add(threadId);
          candidates.push({
            priority: 4,
            updatedAtMs: this.now(),
            phase: "needs_you",
            targetKind: "desktop",
            targetLabel: req.appName,
            actionSummary: cleanSingleLine(req.title || "Waiting for approval", 60),
            threadId,
            targetAppName: req.appName,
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
      const startedAtMs = this.sessionStartedAtMs ?? this.now();
      return {
        visible: true,
        phase: best.phase,
        targetKind: best.targetKind,
        targetLabel: best.targetLabel,
        actionSummary: best.actionSummary,
        startedAtMs,
        ...(best.phase === "paused" ? { pausedAtMs: this.now() } : {}),
        activeCount: Math.max(activeThreadIds.size, this.trayHint?.threadCount ?? 0),
        ...(best.threadId !== undefined ? { threadId: best.threadId } : {}),
        ...(best.targetAppName !== undefined ? { targetAppName: best.targetAppName } : {}),
        ...(best.targetTabId !== undefined ? { targetTabId: best.targetTabId } : {}),
        canResume: best.canResume,
        ...(this.pendingAction !== undefined ? { pendingAction: this.pendingAction } : {}),
      };
    }

    if (this.trayHint && this.trayHint.threadCount > 0) {
      const startedAtMs = this.sessionStartedAtMs ?? this.now();
      const apps = this.trayHint.appCount ?? 0;
      return {
        visible: true,
        phase: "acting",
        targetKind: "desktop",
        targetLabel: "Computer Use",
        actionSummary:
          apps > 0
            ? `${apps} ${apps === 1 ? "app" : "apps"} active`
            : "Active",
        startedAtMs,
        activeCount: this.trayHint.threadCount,
        canResume: false,
        ...(this.pendingAction !== undefined ? { pendingAction: this.pendingAction } : {}),
      };
    }

    return HIDDEN_MINI_HUD_STATE;
  }

  private findThreadAppName(thread: ThreadCuaState): string | undefined {
    for (const cursor of thread.cursors.values()) {
      if (cursor.targetAppName) return cursor.targetAppName;
    }
    for (const tool of thread.runningTools.values()) {
      if (tool.targetAppName) return tool.targetAppName;
    }
    return undefined;
  }

  private emitState(): void {
    const next = this.deriveState();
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
