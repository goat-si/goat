// Pure Live Voice Orb state machine, elapsed formatting, and held-work queue.
// Shared contract reference for Web/Desktop and Mobile parity (see devlog 2026-12-14).
import type { LiveVoiceSessionState } from "@goat2/contracts-rs";

/**
 * Exhaustive 7-state visual contract for the unified Live Voice Orb.
 * Every state pairs an accessible text label + icon with orb motion (never color-only).
 */
export type LiveVoiceOrbVisualState =
  | "connecting"
  | "listening"
  | "user_speaking"
  | "thinking"
  | "assistant_speaking"
  | "muted"
  | "error";

export type LiveVoicePresentation = "expanded" | "docked";

export interface LiveVoiceOrbStateInput {
  readonly sessionState: LiveVoiceSessionState;
  readonly muted: boolean;
  readonly vadActive: boolean;
  readonly inputLevel: number;
  readonly outputLevel: number;
}

export const USER_SPEAKING_RMS_THRESHOLD = 0.08;
export const ASSISTANT_SPEAKING_RMS_THRESHOLD = 0.06;
export const HELD_WORK_MIN_QUIET_MS = 400;

/**
 * Deterministic visual-state precedence shared across Web and Mobile Orb renderers:
 * 1. idle/closed -> null (hidden)
 * 2. error -> "error"
 * 3. connecting -> "connecting"
 * 4. assistant speaking (server state or live remote audio RMS) -> "assistant_speaking"
 * 5. muted -> "muted" (explicit badge stays visible even while assistant finishes speaking)
 * 6. thinking -> "thinking"
 * 7. user speaking (VAD or live mic RMS) -> "user_speaking"
 * 8. interrupted/listening -> "listening"
 */
export function deriveLiveVoiceOrbState(
  input: LiveVoiceOrbStateInput,
): LiveVoiceOrbVisualState | null {
  if (input.sessionState === "idle" || input.sessionState === "closed") {
    return null;
  }
  if (input.sessionState === "error") {
    return "error";
  }
  if (input.sessionState === "connecting") {
    return "connecting";
  }
  if (
    input.sessionState === "speaking" ||
    input.outputLevel >= ASSISTANT_SPEAKING_RMS_THRESHOLD
  ) {
    return "assistant_speaking";
  }
  if (input.muted) {
    return "muted";
  }
  if (input.sessionState === "thinking") {
    return "thinking";
  }
  if (input.vadActive || input.inputLevel >= USER_SPEAKING_RMS_THRESHOLD) {
    return "user_speaking";
  }
  return "listening";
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
  readonly summary: string;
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
