const MAX_ENTITIES = 64;
const MAX_BYTES = 1_048_576;

export class LiveOverlayBuffer<A extends object> {
  private readonly pending = new Map<string, { value: A; bytes: number }>();
  private bytes = 0;
  private reset = false;
  private closed = false;

  offer(key: string, value: A): boolean {
    if (this.closed) return false;
    const bytes = Buffer.byteLength(JSON.stringify(value), "utf8");
    const previous = this.pending.get(key);
    const total = this.bytes - (previous?.bytes ?? 0) + bytes;
    if (total > MAX_BYTES || (previous === undefined && this.pending.size >= MAX_ENTITIES)) {
      this.overflow();
      return false;
    }
    this.pending.set(key, { value, bytes });
    this.bytes = total;
    return true;
  }

  discard(key: string, predicate: (value: A) => boolean): void {
    const item = this.pending.get(key);
    if (item !== undefined && predicate(item.value)) {
      this.pending.delete(key);
      this.bytes -= item.bytes;
    }
  }

  overflow(): void {
    if (this.closed) return;
    this.pending.clear();
    this.bytes = 0;
    this.closed = true;
    this.reset = true;
  }

  take(): A | "reset" | undefined {
    if (this.reset) {
      this.reset = false;
      return "reset";
    }
    const first = this.pending.entries().next();
    if (first.done) return undefined;
    const [key, item] = first.value;
    this.pending.delete(key);
    this.bytes -= item.bytes;
    return item.value;
  }
}
