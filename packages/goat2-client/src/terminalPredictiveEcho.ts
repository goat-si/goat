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

interface Pending {
  readonly char: string;
  readonly sentAt: number;
}

export class TerminalPredictiveEcho {
  /** Smoothed keystroke-to-echo time (ms), or null before the first echo. */
  private srtt: number | null = null;
  private on = false;
  private trusted = false;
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
    this.pending.push({ char: data, sentAt: now });
  }

  /** Output the terminal received. */
  noteOutput(data: string, now: number): void {
    if (this.pending.length === 0) return;
    const text = printableText(data);
    if (text.length === 0) return;
    const echoed = this.pending.slice(0, text.length);
    if (echoed.length !== text.length || echoed.some((entry, index) => entry.char !== text[index])) {
      this.dropPredictions();
      return;
    }
    this.pending = this.pending.slice(text.length);
    for (const entry of echoed) this.sample(now - entry.sentAt);
    this.trusted = true;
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
