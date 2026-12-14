const NORMAL = 16 * 1024;
const BURST = 256 * 1024;
const BACKGROUND_MS = 200;
const encoder = new TextEncoder();
const scratch = new Uint8Array(BURST);

/** Ordered VT input. Only inspect the part that can fit this turn, even on a multi-MiB write.
 * encodeInto never consumes half a surrogate pair. The core still owns all VT parsing. */
export class OutputPacer {
  private queue: string[] = [];
  private head = 0;
  private offset = 0;
  private pendingUnits = 0;
  private returningUnits = 0;
  private remaining = NORMAL;
  private frame = 0;
  private timer: number | null = null;
  private hidden: boolean;
  private hiddenWindow = 0;
  private readonly apply: (data: string, deferred: boolean) => void;

  constructor(hidden: boolean, apply: (data: string, deferred: boolean) => void) {
    this.hidden = hidden;
    this.apply = apply;
  }

  get pending() {
    return this.pendingUnits > 0;
  }
  get queuedUnits() {
    return this.pendingUnits;
  }

  get returning() {
    return this.returningUnits > 0;
  }

  write(data: string): void {
    if (!data) return;
    if (this.hidden && !this.pending && performance.now() >= this.hiddenWindow) {
      this.remaining = NORMAL;
      this.hiddenWindow = performance.now() + BACKGROUND_MS;
    }
    this.queue.push(data);
    this.pendingUnits += data.length;
    if (this.remaining > 0) this.drain(false);
    // Background timers may be heavily throttled. Use incoming wakeups to
    // keep at most 1,048,576 UTF-16 code units queued without losing VT sequences.
    while (this.hidden && this.pendingUnits > 4 * BURST) {
      this.remaining = BURST;
      this.drain(true);
    }
    this.schedule();
  }

  setHidden(hidden: boolean): void {
    if (hidden === this.hidden) return;
    this.cancel();
    this.hidden = hidden;
    // A moving tail must not indefinitely suppress the first frame on return.
    this.returningUnits = hidden ? 0 : this.pendingUnits;
    this.remaining = this.returning ? BURST : NORMAL;
    if (this.returning) this.drain(true);
    if (this.pending || this.remaining !== NORMAL) this.schedule();
  }

  reset(): void {
    this.cancel();
    this.queue.length = 0;
    this.head = this.offset = this.pendingUnits = this.returningUnits = 0;
    this.remaining = NORMAL;
  }

  private cancel(): void {
    if (this.frame) window.cancelAnimationFrame(this.frame);
    if (this.timer !== null) window.clearTimeout(this.timer);
    this.frame = 0;
    this.timer = null;
  }

  private schedule(): void {
    if (this.frame || this.timer !== null) return;
    if (this.hidden) {
      if (this.pending) this.timer = window.setTimeout(this.tick, BACKGROUND_MS);
    } else this.frame = window.requestAnimationFrame(this.tick);
  }

  private readonly tick = () => {
    this.frame = 0;
    this.timer = null;
    this.remaining = NORMAL;
    if (!this.pending) return;
    if (this.hidden) this.hiddenWindow = performance.now() + BACKGROUND_MS;
    if (this.hidden || this.returning || this.pendingUnits > BURST) this.remaining = BURST;
    this.drain(true);
    this.schedule();
  };

  private drain(deferred: boolean): void {
    const start = this.head;
    const parts: string[] = [];
    while (this.pending && this.remaining > 0) {
      const text = this.queue[this.head];
      if (text === undefined) throw new Error("Missing terminal output chunk");
      const part = text.slice(this.offset, this.offset + this.remaining);
      const { read, written } = encoder.encodeInto(part, scratch.subarray(0, this.remaining));
      if (!read) {
        this.remaining = 0;
        break;
      }
      parts.push(part.slice(0, read));
      this.remaining -= written;
      this.pendingUnits -= read;
      this.returningUnits = Math.max(0, this.returningUnits - read);
      this.offset += read;
      if (this.offset === text.length) {
        this.queue[this.head++] = "";
        this.offset = 0;
      }
    }
    if (!this.pending) {
      this.head = this.queue.length = 0;
    } else if (this.head > 256 && this.head !== start && this.head * 2 >= this.queue.length) {
      this.queue = this.queue.slice(this.head);
      this.head = 0;
    }
    if (parts.length) this.apply(parts.join(""), deferred);
  }
}
