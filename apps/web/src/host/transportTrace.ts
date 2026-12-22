// Bounded, payload-free diagnostics of the host connection and the terminal's synchronized output: when a probe was
// answered or ran out, and what the control-frame buffer did. Read when diagnostics are copied.

export type TransportTraceKind =
  | "wake_probe_answered"
  | "wake_probe_timeout"
  | "control_frames_flushed"
  | "control_frames_overflow"
  | "control_frames_expired"
  | "synchronized_output_timeout";

export interface TransportTraceEvent {
  readonly kind: TransportTraceKind;
  readonly at: number;
  /** Milliseconds for a probe or a timeout, frames for the buffer. */
  readonly value: number;
}

const CAPACITY = 100;
const events: TransportTraceEvent[] = [];

export function recordTransportTrace(kind: TransportTraceKind, value: number): void {
  events.push({ kind, at: Date.now(), value: Math.round(value) });
  if (events.length > CAPACITY) events.shift();
}

export function readTransportTrace(): readonly TransportTraceEvent[] {
  return [...events];
}
