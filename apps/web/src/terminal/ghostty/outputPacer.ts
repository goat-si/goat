const NORMAL = 16 * 1024;
const BURST = 256 * 1024;
const BACKGROUND_MS = 200;
const encoder = new TextEncoder();
const EMPTY_CHUNK = new Uint8Array(0);

/**
 * Returns a cut point in `[offset, limit]` that avoids splitting a UTF-8 multi-byte character
 * when more bytes follow in the same chunk. When `allowDefer` is true (bytes were already
 * buffered in this turn) and a valid UTF-8 sequence starts at `offset` and straddles `limit`,
 * returns `offset` so the whole character waits for the next frame's budget.
 */
function utf8SafeCut(chunk: Uint8Array, offset: number, limit: number, allowDefer: boolean): number {
  if (limit >= chunk.byteLength) return chunk.byteLength;
  let cut = limit;
  // Backtrack past up to 3 trailing continuation bytes (0b10xxxxxx) to keep the sequence whole.
  let back = 0;
  while (cut > offset && back < 4 && ((chunk[cut] ?? 0) & 0xc0) === 0x80) {
    cut -= 1;
    back += 1;
  }
  if (cut > offset) return cut;
  // If we backed up to `offset` inside a valid (<= 3 continuation) UTF-8 character and we
  // already emitted earlier bytes this turn, defer the whole character to the next turn.
  if (allowDefer && back > 0 && back < 4) return offset;
  return limit;
}

/** Ordered VT input in raw UTF-8 bytes. Binary PTY output enters with zero TextEncoder work;
 * occasional string writes encode once here and never again in GhosttyTerminalCore. */
export class OutputPacer {
  private queue: Uint8Array[] = [];
  private head = 0;
  private offset = 0;
  private pendingBytes = 0;
  private returningBytes = 0;
  private remaining = NORMAL;
  private frame = 0;
  private timer: number | null = null;
  private hidden: boolean;
  private hiddenWindow = 0;
  private readonly apply: (data: Uint8Array, deferred: boolean, returning: boolean) => void;

  constructor(hidden: boolean, apply: (data: Uint8Array, deferred: boolean, returning: boolean) => void) {
    this.hidden = hidden;
    this.apply = apply;
  }

  get pending() {
    return this.pendingBytes > 0;
  }
  get queuedUnits() {
    return this.pendingBytes;
  }

  get returning() {
    return this.returningBytes > 0;
  }

  write(data: string | Uint8Array): void {
    const bytes = typeof data === "string" ? (data.length === 0 ? null : encoder.encode(data)) : data;
    if (!bytes || bytes.byteLength === 0) return;
    if (this.hidden && !this.pending && performance.now() >= this.hiddenWindow) {
      this.remaining = NORMAL;
      this.hiddenWindow = performance.now() + BACKGROUND_MS;
    }
    this.queue.push(bytes);
    this.pendingBytes += bytes.byteLength;
    if (this.remaining > 0) this.drain(false);
    // Background timers may be heavily throttled. Use incoming wakeups to
    // keep at most 1 MiB queued without losing VT sequences.
    while (this.hidden && this.pendingBytes > 4 * BURST) {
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
    this.returningBytes = hidden ? 0 : this.pendingBytes;
    this.remaining = this.returning ? BURST : NORMAL;
    if (this.returning) this.drain(true);
    if (this.pending || this.remaining !== NORMAL) this.schedule();
  }

  reset(): void {
    this.cancel();
    this.queue.length = 0;
    this.head = this.offset = this.pendingBytes = this.returningBytes = 0;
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
    if (this.hidden || this.returning || this.pendingBytes > BURST) this.remaining = BURST;
    this.drain(true);
    this.schedule();
  };

  private drain(deferred: boolean): void {
    const start = this.head;
    const returning = this.returningBytes > 0;
    const parts: Uint8Array[] = [];
    let totalBytes = 0;
    while (this.pending && this.remaining > 0) {
      const chunk = this.queue[this.head];
      if (chunk === undefined) throw new Error("Missing terminal output chunk");
      const limit = Math.min(chunk.byteLength, this.offset + this.remaining);
      const end = utf8SafeCut(chunk, this.offset, limit, totalBytes > 0);
      const written = end - this.offset;
      if (written <= 0) {
        this.remaining = 0;
        break;
      }
      parts.push(this.offset === 0 && end === chunk.byteLength ? chunk : chunk.subarray(this.offset, end));
      totalBytes += written;
      this.remaining -= written;
      this.pendingBytes -= written;
      this.returningBytes = Math.max(0, this.returningBytes - written);
      this.offset = end;
      if (this.offset === chunk.byteLength) {
        this.queue[this.head++] = EMPTY_CHUNK;
        this.offset = 0;
      }
    }
    if (!this.pending) {
      this.head = this.queue.length = 0;
    } else if (this.head > 256 && this.head !== start && this.head * 2 >= this.queue.length) {
      this.queue = this.queue.slice(this.head);
      this.head = 0;
    }
    if (parts.length === 1) {
      const only = parts[0];
      if (only !== undefined) this.apply(only, deferred, returning);
    } else if (parts.length > 1) {
      const merged = new Uint8Array(totalBytes);
      let cursor = 0;
      for (const part of parts) {
        merged.set(part, cursor);
        cursor += part.byteLength;
      }
      this.apply(merged, deferred, returning);
    }
  }
}
