/** "maybe": the person only pressed something. GOAT cannot see whether that changed anything in the app. */
export type Unsaved = "no" | "maybe" | "yes";

/** What became of the last change of a page, by a person or an agent: nothing stored it yet, it is stored, or that was refused. */
export type LastChange = "open" | "stored" | "refused";

/** What an agent's call stores right after it says nothing about the words of the person. */
const AFTER_CALL_MS = 5_000;

/** An app stores a change a moment after it. GOAT Canvas takes 0.9 s on screen and up to 2.1 s out of sight, where timers are slower. */
const STORES_WITHIN_MS = 2_500;
/** One change can take several writes, each after the one before. */
const NEXT_WRITE_MS = 500;

/**
 * Whether a page may hold something that the person did in it and that is not stored. Everything done counts as stored once
 * a write succeeds that began later, unless the write is an agent's. A key whose last write failed is not stored.
 */
export class UnsavedInput {
  private presses = 0;
  private changedAt = 0;
  private saved = 0;
  private calls = 0;
  private lastCall = -Infinity;
  private steps = 0;
  /** An agent was the last to act in the page itself. What a busy page tells late is the agent's too, until the person acts. */
  private isAgents = false;
  /** When an agent last acted there. Infinity: it does now. The person who comes in between ends it. */
  private stepAt = -Infinity;
  /** Keys whose last write was refused, and whether it was an agent's. */
  private readonly failed = new Map<string, boolean>();
  private reported: Unsaved = "no";
  private writes = 0;
  private storedBy = 0;
  private changes = 0;
  private stored = 0;
  /** Writes that take long. One change can need several, so an earlier one proves nothing then. */
  private slow = 0;
  private readonly report: (unsaved: Unsaved) => void;
  private readonly settles: (at: number, last: LastChange) => void;

  /**
   * `settles`: until when something done in the page, by a person or an agent, may still have to be stored. Infinity: a call or a
   * write is under way.
   */
  constructor(report: (unsaved: Unsaved) => void, settles: (at: number, last: LastChange) => void = () => {}) {
    this.report = report;
    this.settles = settles;
  }

  /** `changed`: only a write that begins after this stores it. */
  private waits(ms: number, changed = false): void {
    if (changed) this.changes += 1;
    this.storedBy = Math.max(this.storedBy, Date.now() + ms);
    this.settles(this.calls > 0 || this.steps > 0 || this.writes > 0 ? Infinity : this.storedBy,
      this.failed.size > 0 ? "refused" : this.calls === 0 && this.steps === 0 && this.slow === 0 && this.stored === this.changes ? "stored" : "open");
  }

  /** `changed`: typed, pasted, dropped or dragged, and not only pressed. */
  input(changed: boolean): void {
    if (changed) this.waits(STORES_WITHIN_MS, true);
    if (this.isAgents) return;
    this.presses += 1;
    if (changed) this.changedAt = this.presses;
    this.tell(true);
  }

  /** An agent uses the mouse and the keyboard in the page itself. Until the person comes in between, what arrives is not theirs. */
  stepStarts(): void {
    this.steps += 1;
    this.isAgents = true;
    this.stepAt = Infinity;
    this.waits(0, true);
  }

  stepEnds(): void {
    this.steps -= 1;
    if (this.steps === 0 && this.stepAt === Infinity) this.stepAt = Date.now();
    this.waits(STORES_WITHIN_MS, true);
  }

  personActs(): void {
    this.isAgents = false;
    this.stepAt = -Infinity;
  }

  callStarts(): void {
    this.calls += 1;
    this.waits(0, true);
  }

  callEnds(): void {
    this.calls -= 1;
    this.lastCall = Date.now();
    this.waits(STORES_WITHIN_MS, true);
  }

  write(key: string, answer: Promise<{ readonly ok: boolean; readonly code?: string | undefined; readonly conflictKey?: string | undefined }>): void {
    const isOfAgent = this.calls > 0 || Date.now() - Math.max(this.lastCall, this.stepAt) < AFTER_CALL_MS;
    const upTo = isOfAgent ? 0 : this.presses;
    const { changes } = this;
    this.writes += 1;
    this.waits(0);
    let isSlow = false;
    const slow = setTimeout(() => {
      isSlow = true;
      this.slow += 1;
      this.waits(0);
    }, NEXT_WRITE_MS);
    void answer.then(({ ok, code, conflictKey }) => {
      clearTimeout(slow);
      this.writes -= 1;
      if (isSlow) this.slow -= 1;
      // A value that lost against a newer one is stored too, as a copy.
      if (ok || conflictKey) {
        this.saved = Math.max(this.saved, upTo);
        this.stored = Math.max(this.stored, changes);
        this.failed.delete(key);
      } else if (code !== "conflict") this.failed.set(key, isOfAgent && this.failed.get(key) !== false);
      // The write before may have arrived without its answer.
      else if (this.failed.get(key)) this.failed.delete(key);
      // The app got what is stored now, and writes again if its own change is missing there.
      const isLost = code === "conflict" && !conflictKey;
      this.waits(isLost ? STORES_WITHIN_MS : NEXT_WRITE_MS, isLost);
      this.tell();
    });
  }

  private tell(isInput = false): void {
    const unsaved = [...this.failed.values()].includes(false) || this.changedAt > this.saved ? "yes" : this.presses > this.saved ? "maybe" : "no";
    if (isInput || unsaved !== this.reported) this.report(unsaved);
    this.reported = unsaved;
  }
}
