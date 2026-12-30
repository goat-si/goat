// Predictive local echo for high-RTT terminals (overlay only; never mutates terminal state).
// Password-echo safety: only single printable ASCII keys typed after output arrived can confirm an epoch;
// any non-echo printable output, overdue deadline, idle gap (TRUST_IDLE_MS), or non-ASCII/control input drops trust.
// Callers must also reset while an IME composes or the alternate screen is active.

export const PREDICT_ON_RTT_MS = 60;
export const PREDICT_OFF_RTT_MS = 30;
export const RTT_EWMA_ALPHA = 0.125;
export const MAX_PENDING_PREDICTIONS = 64;
export const PREDICTION_MIN_DEADLINE_MS = 1_000;
export const TRUST_IDLE_MS = 1_000;

interface Pending {
  readonly char: string;
  readonly sentAt: number;
  readonly afterOutput: boolean;
}

export class TerminalPredictiveEcho {
  private srtt: number | null = null;
  private on = false;
  private trusted = false;
  private sawOutput = false;
  private lastConfirmedAt = Number.NEGATIVE_INFINITY;
  private pending: Pending[] = [];

  get roundTripMs(): number | null {
    return this.srtt;
  }

  get active(): boolean {
    return this.on;
  }

  get predicted(): string {
    return this.on && this.trusted ? this.pending.map((entry) => entry.char).join("") : "";
  }

  get deadline(): number | null {
    const oldest = this.pending[0];
    if (oldest === undefined) return null;
    return oldest.sentAt + Math.max(PREDICTION_MIN_DEADLINE_MS, 4 * (this.srtt ?? 0));
  }

  noteInput(data: string, now: number): void {
    if (!isPredictable(data) || this.pending.length >= MAX_PENDING_PREDICTIONS) {
      this.reset();
      return;
    }
    if (this.trusted && now - this.lastConfirmedAt > TRUST_IDLE_MS) this.trusted = false;
    this.pending.push({ char: data, sentAt: now, afterOutput: this.sawOutput });
  }

  noteOutput(data: string, now: number): void {
    const text = printableText(data);
    if (text.length === 0) return;
    const echoed = this.pending.slice(0, text.length);
    const isEcho =
      echoed.length === text.length &&
      echoed[0]?.afterOutput === true &&
      echoed.every((entry, index) => entry.char === text[index]);
    this.sawOutput = true;
    if (!isEcho) {
      this.dropPredictions();
      return;
    }
    this.pending = this.pending.slice(text.length);
    for (const entry of echoed) this.sample(now - entry.sentAt);
    this.trusted = true;
    this.lastConfirmedAt = now;
  }

  expire(now: number): boolean {
    const deadline = this.deadline;
    if (deadline === null || now < deadline) return false;
    this.dropPredictions();
    return true;
  }

  reset(): void {
    this.dropPredictions();
    this.sawOutput = false;
  }

  private dropPredictions(): void {
    this.pending = [];
    this.trusted = false;
  }

  private sample(ms: number): void {
    const value = Math.max(0, ms);
    this.srtt = this.srtt === null ? value : this.srtt + RTT_EWMA_ALPHA * (value - this.srtt);
    if (!this.on && this.srtt > PREDICT_ON_RTT_MS) this.on = true;
    else if (this.on && this.srtt < PREDICT_OFF_RTT_MS) this.on = false;
  }
}

function isPredictable(data: string): boolean {
  if (data.length !== 1) return false;
  const code = data.charCodeAt(0);
  return code >= 0x20 && code <= 0x7e;
}

function printableText(data: string): string {
  return data
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "")
    .replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "")
    .replace(/\x1b[@-_]/g, "")
    .replace(/[^\x20-\x7e]/g, "");
}
