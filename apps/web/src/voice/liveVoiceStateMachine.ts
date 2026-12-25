// Pure Live Voice Orb state machine, elapsed formatting, and held-work queue.
// Shared contract reference for Web/Desktop and Mobile parity (see devlog 2026-12-14).
import type { LiveV2InputPhase, LiveV2OutputPhase, LiveVoiceSessionState } from "@goat2/contracts-rs";
import type { LiveVoiceUiSnapshot, StartLiveVoiceInput } from "./liveVoiceStore.ts";

/**
 * The visual states of a Live call. Every state pairs a glyph and words with the orb (never color alone).
 * "Needs your OK" is an overlay on whichever state is current, and the docked pill is a presentation, so
 * neither is a member here.
 */
export type LiveVoiceOrbVisualState =
  | "setup_needed"
  | "connecting"
  | "listening"
  | "user_speaking"
  | "thinking"
  | "working"
  | "assistant_speaking"
  | "interrupted"
  | "muted"
  | "reconnecting"
  | "switching"
  | "ended"
  | "error";

export type LiveVoicePresentation = "expanded" | "docked";

export interface LiveVoiceOrbStateInput {
  readonly sessionState: LiveVoiceSessionState;
  readonly muted: boolean;
  readonly vadActive: boolean;
  readonly inputLevel: number;
  readonly outputLevel: number;
  /** Activity cards that are running right now. */
  readonly runningActivityCount?: number | undefined;
  /** Wall-clock time of the last barge-in, or null. */
  readonly interruptedAtMs?: number | null | undefined;
  readonly nowMs?: number | undefined;
  readonly reconnecting?: boolean | undefined;
  readonly switching?: boolean | undefined;
  /** The call ended and its transcript stays on screen. */
  readonly ended?: boolean | undefined;
  /** No usable connection exists on this host. */
  readonly setupNeeded?: boolean | undefined;
  /** The v2 host's own view of the call, when the session runs on the v2 wire. */
  readonly phase?: { readonly input: LiveV2InputPhase; readonly output: LiveV2OutputPhase } | null | undefined;
  /**
   * The meter's latched view of the microphone (enter at USER_SPEAKING_RMS_THRESHOLD, leave below
   * USER_SPEAKING_RMS_RELEASE after a short hold). When given it replaces the raw level test, so a level hovering at
   * the threshold cannot flicker between two states.
   */
  readonly inputSpeaking?: boolean | undefined;
}

export const USER_SPEAKING_RMS_THRESHOLD = 0.08;
/** Once "hearing you" shows, the level must fall below this to leave it (hysteresis against flicker). */
export const USER_SPEAKING_RMS_RELEASE = 0.05;
export const ASSISTANT_SPEAKING_RMS_THRESHOLD = 0.08;
export const HELD_WORK_MIN_QUIET_MS = 400;
export const INTERRUPTED_VISIBLE_MS = 1_200;

/**
 * Canonical precedence shared by the Web and Mobile renderers, highest first: ended, error (setup needed is the
 * error with nothing to connect to), connecting, reconnecting, switching, muted, hearing you, interrupted (1.2 s),
 * speaking, working, thinking, listening. Idle and a closed call that is not kept on screen show nothing.
 * On the v2 wire the host's phase frame decides hearing, speaking, interrupted and thinking; audio levels only
 * animate the orb.
 */
export function deriveLiveVoiceOrbState(
  input: LiveVoiceOrbStateInput,
): LiveVoiceOrbVisualState | null {
  if (input.ended) return "ended";
  if (input.sessionState === "idle" || input.sessionState === "closed") return null;
  if (input.sessionState === "error") return input.setupNeeded ? "setup_needed" : "error";
  if (input.reconnecting) return "reconnecting";
  if (input.switching) return "switching";
  if (input.sessionState === "connecting") return "connecting";
  if (input.muted || input.phase?.input === "muted") return "muted";
  const working = (input.runningActivityCount ?? 0) > 0;
  if (input.phase) {
    if (input.phase.input === "speech") return "user_speaking";
    if (input.phase.output === "cut") return "interrupted";
    if (input.phase.output === "playing") return "assistant_speaking";
    if (input.phase.output === "thinking") return working ? "working" : "thinking";
    return working ? "working" : "listening";
  }
  const hearing = input.inputSpeaking ?? input.inputLevel >= USER_SPEAKING_RMS_THRESHOLD;
  if (input.vadActive || hearing) return "user_speaking";
  const sinceInterrupt =
    input.interruptedAtMs === null || input.interruptedAtMs === undefined
      ? Number.POSITIVE_INFINITY
      : (input.nowMs ?? Date.now()) - input.interruptedAtMs;
  if (sinceInterrupt >= 0 && sinceInterrupt < INTERRUPTED_VISIBLE_MS) return "interrupted";
  if (input.sessionState === "speaking" || input.outputLevel >= ASSISTANT_SPEAKING_RMS_THRESHOLD) {
    return "assistant_speaking";
  }
  if (working) return "working";
  if (input.sessionState === "thinking") return "thinking";
  return "listening";
}

/** Whether Stop speaking has anything to stop. */
export function canStopLiveVoiceSpeaking(state: LiveVoiceOrbVisualState | null): boolean {
  return state === "assistant_speaking" || state === "thinking" || state === "working";
}

export function formatLiveVoiceElapsed(startedAtMs: number | null, nowMs = Date.now()): string {
  if (startedAtMs === null) return "00:00";
  const totalSec = Math.max(0, Math.floor((nowMs - startedAtMs) / 1_000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

export interface HeldWorkAnnouncement {
  readonly id: string;
  /** The words, or how to find them when they are said: what a call may quote can change while they wait. */
  readonly summary: string | (() => string);
  readonly threadId?: string | undefined;
  readonly createdAtMs: number;
}

/**
 * Line-idle gated queue for async background work announcements during a Live Voice call.
 * Waits until the user's mic has been quiet for >= 400ms and the assistant is not speaking;
 * if the user barges in before any audio played (`playedMs === 0`), the item re-queues at head.
 */
export class LiveVoiceHeldWorkQueue {
  readonly #items: HeldWorkAnnouncement[] = [];
  #inFlight: HeldWorkAnnouncement | null = null;
  readonly #maxItems: number;

  constructor(maxItems = 16) {
    this.#maxItems = Math.max(1, maxItems);
  }

  get size(): number {
    return this.#items.length;
  }

  get inFlight(): HeldWorkAnnouncement | null {
    return this.#inFlight;
  }

  enqueue(item: HeldWorkAnnouncement): void {
    if (this.#items.some((existing) => existing.id === item.id)) return;
    if (this.#inFlight?.id === item.id) return;
    if (this.#items.length >= this.#maxItems) {
      this.#items.shift();
    }
    this.#items.push(item);
  }

  /** Pops the next item only when the audio line is idle (quiet >= 400ms & speaker idle). */
  takeWhenLineIdle(localMicQuietMs: number, speakerIdle: boolean): HeldWorkAnnouncement | null {
    if (this.#inFlight !== null) return null;
    if (!speakerIdle || localMicQuietMs < HELD_WORK_MIN_QUIET_MS) return null;
    const next = this.#items.shift() ?? null;
    this.#inFlight = next;
    return next;
  }

  /** Called when an announcement finishes or is interrupted by barge-in. */
  settleInFlight(playedMs: number): boolean {
    const active = this.#inFlight;
    this.#inFlight = null;
    if (!active) return false;
    if (playedMs <= 0) {
      this.#items.unshift(active);
      return true;
    }
    return false;
  }

  clear(): void {
    this.#items.length = 0;
    this.#inFlight = null;
  }
}

/** The in-call shortcuts as shown in tooltips. Key names are not translated. */
export const LIVE_VOICE_SHORTCUTS = Object.freeze({ mute: "Alt+M", stopSpeaking: "Alt+.", type: "Alt+T", collapse: "Esc" });

export interface HeldWorkNotifier {
  readonly enqueue: (id: string, summary: string | (() => string)) => void;
  /** Announces the next held notice when the line is quiet. */
  readonly flushIfQuiet: () => void;
  /** The reply that carried a notice finished. */
  readonly settle: () => void;
  /** The person interrupted: a notice that was not heard goes back to the head of the queue. */
  readonly interrupt: () => void;
  readonly clear: () => void;
}

/** Background-work notices of a call: held until nobody speaks, announced one at a time. */
export function createHeldWorkNotifier(deps: {
  readonly lineQuiet: () => boolean;
  readonly micQuietMs: () => number;
  readonly announce: (summary: string) => void;
}): HeldWorkNotifier {
  const queue = new LiveVoiceHeldWorkQueue();
  let startedAtMs = 0;
  const flushIfQuiet = () => {
    if (!deps.lineQuiet()) return;
    const next = queue.takeWhenLineIdle(deps.micQuietMs(), true);
    if (!next) return;
    startedAtMs = Date.now();
    deps.announce(typeof next.summary === "string" ? next.summary : next.summary());
  };
  return {
    enqueue(id, summary) {
      queue.enqueue({ id, summary, createdAtMs: Date.now() });
      flushIfQuiet();
    },
    flushIfQuiet,
    settle() {
      if (queue.inFlight !== null) queue.settleInFlight(Math.max(1, Date.now() - startedAtMs));
      flushIfQuiet();
    },
    interrupt() {
      if (queue.inFlight !== null) queue.settleInFlight(Math.max(0, Date.now() - startedAtMs));
    },
    clear: () => queue.clear(),
  };
}

/** What a key press means during a call; the session carries it out. Bare Escape never ends a call. */
export type LiveVoiceKeyAction = "mute" | "stop_speaking" | "type" | "close" | "exit_typing" | "collapse";

export function resolveLiveVoiceKey(
  event: { readonly key: string; readonly code: string; readonly altKey: boolean; readonly metaKey: boolean; readonly ctrlKey: boolean; readonly shiftKey: boolean },
  call: { readonly active: boolean; readonly terminalView: boolean; readonly expanded: boolean; readonly typing: boolean; readonly canType: boolean },
  context: { readonly inTextField: boolean; readonly escapeOwned: boolean },
): LiveVoiceKeyAction | null {
  if (event.altKey && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
    // In-call shortcuts yield to text fields outside the panel, where Alt types characters.
    if (!call.active || context.inTextField) return null;
    if (event.code === "KeyM") return "mute";
    if (event.code === "Period") return "stop_speaking";
    return event.code === "KeyT" && call.canType ? "type" : null;
  }
  if (event.key !== "Escape" || context.escapeOwned) return null;
  if (call.terminalView) return "close";
  if (!call.active || !call.expanded) return null;
  return call.typing ? "exit_typing" : "collapse";
}

export const LIVE_VOICE_IDLE_SNAPSHOT: LiveVoiceUiSnapshot = Object.freeze({
  scopeKey: null,
  sessionId: null,
  mode: null,
  transport: null,
  state: "idle",
  presentation: "expanded",
  muted: false,
  vadActive: false,
  turnId: 0,
  startedAtMs: null,
  contextLabel: null,
  activeThreadId: null,
  activeBotId: null,
  botName: null,
  lastBargeInTurnId: null,
  error: null,
  errorCause: null,
  callId: 0,
  protocol: 1,
  canType: false,
  endedAtMs: null,
  reconnecting: false,
  switching: false,
  interruptedAtMs: null,
  speakerMuted: false,
  limitAtMs: null,
  targetMode: "follow",
  replyPaused: false,
  linkedChatsAllowed: false,
  phase: null,
  noticeCause: null,
  typing: false,
  v2Transport: null,
  retryAtMs: null,
});

/** A text field outside the Live panel: Alt shortcuts must not swallow what the person types there. */
export function isOutsideLiveTextField(target: EventTarget | null): boolean {
  if (typeof HTMLElement === "undefined" || !(target instanceof HTMLElement)) return false;
  if (target.closest("[data-live-voice-panel]")) return false;
  return target.isContentEditable || target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT";
}

/** What stays the same for one call across its sessions and its ended or failed view. */
export function liveVoiceCallIdentity(
  snap: LiveVoiceUiSnapshot,
): Pick<LiveVoiceUiSnapshot, "scopeKey" | "mode" | "transport" | "contextLabel" | "activeThreadId" | "activeBotId" | "botName" | "callId" | "targetMode" | "speakerMuted" | "startedAtMs"> {
  const { scopeKey, mode, transport, contextLabel, activeThreadId, activeBotId, botName, callId, targetMode, speakerMuted, startedAtMs } = snap;
  return { scopeKey, mode, transport, contextLabel, activeThreadId, activeBotId, botName, callId, targetMode, speakerMuted, startedAtMs };
}

/** The start input that reaches the call's current target again (reconnect, "Call again"), or null before any call. */
export function liveVoiceInputOf(snap: LiveVoiceUiSnapshot): StartLiveVoiceInput | null {
  if (!snap.scopeKey || !snap.mode) return null;
  return {
    scopeKey: snap.scopeKey,
    mode: snap.mode,
    threadId: snap.activeThreadId ?? undefined,
    botId: snap.activeBotId ?? undefined,
    botName: snap.botName ?? undefined,
    contextLabel: snap.contextLabel ?? undefined,
    targetMode: snap.targetMode,
  };
}
