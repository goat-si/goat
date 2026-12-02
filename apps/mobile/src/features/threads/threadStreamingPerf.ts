import { useEffect, useRef, useState } from "react";
import type { ThreadFeedRow } from "./pending-thread-feed";

/** Cooldown after streaming stops before post-stream fold/status layout transitions run. */
export const STREAM_SETTLING_GUARD_MS = 600;

export type StreamingSettlePhase = "idle" | "streaming" | "settling";

export interface StreamingSettlingGuardState {
  readonly phase: StreamingSettlePhase;
  readonly isStreaming: boolean;
  readonly isSettling: boolean;
  /** True while actively streaming or within the 600ms post-stream settling guard window. */
  readonly isGuarded: boolean;
}

/**
 * Prevents auxiliary git/terminal/branch RPCs from firing when a thread route opens
 * before its conversation detail has arrived (unless it is a local pending creation).
 */
export function shouldLoadThreadAuxiliaryQueries(input: {
  readonly hasDetail: boolean;
  readonly hasPendingCreation: boolean;
}): boolean {
  return input.hasDetail || input.hasPendingCreation;
}

/**
 * Checks from the tail of the feed whether any assistant message is actively streaming.
 * O(1) in the common case where the active reply is at the end of the timeline.
 */
export function hasActiveStreamingFeedRow(rows: ReadonlyArray<ThreadFeedRow>): boolean {
  for (let i = rows.length - 1; i >= 0; i -= 1) {
    const entry = rows[i];
    if (entry?.type === "message" && entry.message.role === "assistant" && entry.message.streaming) {
      return true;
    }
  }
  return false;
}

/**
 * Holds a 600ms settling guard after streaming transitions from true -> false so rapid
 * stream completions or status flips do not trigger layout or full-feed re-render storms.
 */
export function useStreamingSettlingGuard(
  streaming: boolean,
  guardMs = STREAM_SETTLING_GUARD_MS,
): StreamingSettlingGuardState {
  const [phase, setPhase] = useState<StreamingSettlePhase>(() =>
    streaming ? "streaming" : "idle",
  );
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    if (streaming) {
      // oxlint-disable-next-line react/set-state-in-effect -- Streaming transition arms the guard immediately and cancels any pending settle timer.
      setPhase((current) => (current === "streaming" ? current : "streaming"));
      return;
    }
    setPhase((current) => {
      if (current === "idle") return current;
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        setPhase("idle");
      }, guardMs);
      return "settling";
    });
    return () => {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [streaming, guardMs]);

  const effectivePhase: StreamingSettlePhase = streaming ? "streaming" : phase;
  return {
    phase: effectivePhase,
    isStreaming: effectivePhase === "streaming",
    isSettling: effectivePhase === "settling",
    isGuarded: effectivePhase !== "idle",
  };
}
