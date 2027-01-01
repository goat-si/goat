/** "maybe": the person only pressed something. GOAT cannot see whether that changed anything in the app. */
export type Unsaved = "no" | "maybe" | "yes";

/** What an agent's call stores right after it says nothing about the words of the person. */
const AFTER_CALL_MS = 5_000;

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
  private readonly failed = new Set<string>();
  private reported: Unsaved = "no";
  private readonly report: (unsaved: Unsaved) => void;

  constructor(report: (unsaved: Unsaved) => void) {
    this.report = report;
  }

  /** `changed`: typed, pasted, dropped or dragged, and not only pressed. */
  input(changed: boolean): void {
    this.presses += 1;
    if (changed) this.changedAt = this.presses;
    this.tell(true);
  }

  callStarts(): void {
    this.calls += 1;
  }

  callEnds(): void {
    this.calls -= 1;
    this.lastCall = Date.now();
  }

  write(key: string, answer: Promise<{ readonly ok: boolean; readonly conflictKey?: string | undefined }>): void {
    const isOfAgent = this.calls > 0 || Date.now() - this.lastCall < AFTER_CALL_MS;
    const upTo = isOfAgent ? 0 : this.presses;
    void answer.then(({ ok, conflictKey }) => {
      // A value that lost against a newer one is stored too, as a copy.
      if (ok || conflictKey) {
        this.saved = Math.max(this.saved, upTo);
        this.failed.delete(key);
      } else this.failed.add(key);
      this.tell();
    });
  }

  private tell(isInput = false): void {
    const unsaved = this.failed.size > 0 || this.changedAt > this.saved ? "yes" : this.presses > this.saved ? "maybe" : "no";
    if (isInput || unsaved !== this.reported) this.report(unsaved);
    this.reported = unsaved;
  }
}
