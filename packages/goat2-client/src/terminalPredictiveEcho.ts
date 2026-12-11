// Predictive local echo for terminals whose echo comes back slowly (remote machines; Perf-R6c).
//
// While the round trip from a keystroke to its echo is long, a typed character can be drawn at the cursor before the
// host sends it back. The predictor decides what to draw; it never writes into the terminal's own state.
//
// - Round trip: an EWMA of keystroke-to-echo times (only echoes that matched a typed character count). Predictions turn
//   on above PREDICT_ON_RTT_MS and off below PREDICT_OFF_RTT_MS (hysteresis, so a round trip near one bound does not
//   flicker them on and off).
// - Trust: a keystroke is shown only once an earlier one since the last control key was echoed back (an "epoch"). A
//   prompt that does not echo (a password) never confirms its epoch, so nothing typed there is ever drawn.
//   Three rules keep a prompt from passing for an echo: only a key typed after printed output arrived in its epoch
//   can confirm it (a key typed ahead of the prompt cannot, even when the prompt's first chunk is that character);
//   any printed text that is not an echo ends the trust, even with nothing pending (a program that prints a prompt
//   and stops echoing); and trust lapses TRUST_IDLE_MS after the last confirmed echo. Only the host can know for sure
//   that echo is off: a program that turns echo off without printing anything, within a second of an echoed key,
//   would still have its next keys drawn until their deadline.
// - Only plain printable ASCII typed one character at a time is predicted. Anything else (Enter, Backspace, arrows,
//   control and escape sequences, pastes, non-ASCII text and IME commits) ends the epoch and drops what is drawn; the
//   caller also resets the predictor while an IME composes and while the alternate screen is up.
// - Output confirms keys only when its printable text is exactly the next pending keys and nothing else. Any other
//   printed text (a prompt that arrived after keys were typed ahead, program output, a line editor that redraws the
//   whole line) drops every prediction and the epoch's trust, so text that merely contains a typed character can never
//   make a no-echo line trusted. A key not echoed within its deadline does the same. Output with no printable text
//   (cursor moves, colors) confirms nothing and drops nothing.

/** Round trip above which predictions turn on (ms). */
export const PREDICT_ON_RTT_MS = 60;
/** Round trip below which they turn off again (ms). */
export const PREDICT_OFF_RTT_MS = 30;
/** EWMA weight of a new round-trip sample. */
export const RTT_EWMA_ALPHA = 0.125;
/** Characters kept pending at most; more typed ahead end the epoch. */
export const MAX_PENDING_PREDICTIONS = 64;
/** A pending character not echoed after max(this, 4 x round trip) ends the epoch (ms). */
export const PREDICTION_MIN_DEADLINE_MS = 1_000;
/** Trust lapses this long after the last confirmed echo (ms). */
export const TRUST_IDLE_MS = 1_000;

interface Pending {
  readonly char: string;
  readonly sentAt: number;
  /** Typed after printed output arrived in this epoch: only such a key can confirm it. */
  readonly afterOutput: boolean;
}

export class TerminalPredictiveEcho {
  /** Smoothed keystroke-to-echo time (ms), or null before the first echo. */
  private srtt: number | null = null;
  private on = false;
  private trusted = false;
  /** Printed output arrived since the last reset (the line's prompt is up). */
  private sawOutput = false;
  private lastConfirmedAt = Number.NEGATIVE_INFINITY;
  private pending: Pending[] = [];

  /** Smoothed round trip (ms), or null before the first echo. */
  get roundTripMs(): number | null {
    return this.srtt;
  }

  /** True while the round trip is long enough to draw predictions (hysteresis). */
  get active(): boolean {
    return this.on;
  }

  /** The characters to draw at the cursor now: empty unless active and the epoch's echo is confirmed. */
  get predicted(): string {
    return this.on && this.trusted ? this.pending.map((entry) => entry.char).join("") : "";
  }

  /** When the oldest pending character expires (ms, same clock as `now`), or null with nothing pending. */
  get deadline(): number | null {
    const oldest = this.pending[0];
    if (oldest === undefined) return null;
    return oldest.sentAt + Math.max(PREDICTION_MIN_DEADLINE_MS, 4 * (this.srtt ?? 0));
  }

  /** Input the terminal sent (typed text or encoded keys). */
  noteInput(data: string, now: number): void {
    if (!isPredictable(data) || this.pending.length >= MAX_PENDING_PREDICTIONS) {
      this.reset();
      return;
    }
    if (this.trusted && now - this.lastConfirmedAt > TRUST_IDLE_MS) this.trusted = false;
    this.pending.push({ char: data, sentAt: now, afterOutput: this.sawOutput });
  }

  /** Output the terminal received. */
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

  /** Ends predictions whose echo is overdue; true when it dropped something. */
  expire(now: number): boolean {
    const deadline = this.deadline;
    if (deadline === null || now < deadline) return false;
    this.dropPredictions();
    return true;
  }

  /** Drops everything pending and the epoch's trust (a control key, an IME composition, the alternate screen). */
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

/** One printable ASCII character (space to tilde). */
function isPredictable(data: string): boolean {
  if (data.length !== 1) return false;
  const code = data.charCodeAt(0);
  return code >= 0x20 && code <= 0x7e;
}

/** The output's printable ASCII text with escape sequences removed (CSI, OSC and two-character escapes). */
function printableText(data: string): string {
  return data
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "")
    .replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "")
    .replace(/\x1b[@-_]/g, "")
    .replace(/[^\x20-\x7e]/g, "");
}
