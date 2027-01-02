/** Default coalescing window (ms) for rapid typed printable terminal input. */
export const TERMINAL_INPUT_BATCH_MS = 4;
export const TERMINAL_CTRL_C = "\x03";

const DEFAULT_MAX_BATCH_CHARS = 256;
const ASCII_CONTROL_RE = /[\x00-\x1f\x7f]/;

/** Pure printable text without ASCII control bytes (never Ctrl+C, Enter, or Escape sequences). */
export function isBatchableTerminalInput(data: string): boolean {
  return data.length > 0 && !ASCII_CONTROL_RE.test(data);
}

/**
 * Splits `data` around every Ctrl+C (0x03) byte so an interrupt is never coalesced with adjacent
 * characters before or after it.
 */
export function splitCtrlCBarrier(data: string): string[] {
  if (data.length === 0) return [];
  if (!data.includes(TERMINAL_CTRL_C)) return [data];
  const segments: string[] = [];
  let start = 0;
  for (let index = 0; index < data.length; index += 1) {
    if (data[index] !== TERMINAL_CTRL_C) continue;
    if (index > start) segments.push(data.slice(start, index));
    segments.push(TERMINAL_CTRL_C);
    start = index + 1;
  }
  if (start < data.length) segments.push(data.slice(start));
  return segments;
}

/**
 * Removes trailing CR/LF newlines from text drag-dropped into a terminal so dropped snippets
 * never auto-execute on drop while preserving internal line breaks.
 */
export function stripDroppedTerminalNewlines(text: string): string {
  return text.replace(/[\r\n]+$/, "");
}

/** Returns true when a DataTransfer carries an internal GOAT drag MIME type. */
export function isInternalGoatDrag(
  dataTransfer: Pick<DataTransfer, "types"> | null | undefined,
): boolean {
  const types = dataTransfer?.types;
  if (!types) return false;
  for (const type of Array.from(types)) {
    if (type.startsWith("application/x-goat") || type.startsWith("text/x-goat")) return true;
  }
  return false;
}

/**
 * Installs dragover/drop listeners on a terminal mount so dropped text pastes safely without
 * auto-executing trailing newlines while ignoring internal GOAT drags and keeping drop bubbling.
 */
export function installTerminalDropHandlers(
  mount: HTMLElement,
  hooks: {
    readonly isDisposed: () => boolean;
    readonly isInputBlocked: () => boolean;
    readonly onDropText: (strippedText: string) => void;
  },
): () => void {
  const onDragOver = (event: DragEvent) => {
    if (hooks.isDisposed() || hooks.isInputBlocked()) return;
    const transfer = event.dataTransfer;
    if (!transfer || isInternalGoatDrag(transfer)) return;
    const types = Array.from(transfer.types ?? []);
    if (!types.includes("text/plain") && !types.includes("Text")) return;
    event.preventDefault();
    transfer.dropEffect = "copy";
  };
  const onDrop = (event: DragEvent) => {
    if (hooks.isDisposed()) return;
    const transfer = event.dataTransfer;
    if (!transfer || isInternalGoatDrag(transfer)) return;
    const raw = transfer.getData("text/plain") || transfer.getData("Text") || "";
    if (raw.length === 0) return;
    event.preventDefault();
    if (hooks.isInputBlocked()) return;
    hooks.onDropText(stripDroppedTerminalNewlines(raw));
  };
  mount.addEventListener("dragover", onDragOver);
  mount.addEventListener("drop", onDrop);
  return () => {
    mount.removeEventListener("dragover", onDragOver);
    mount.removeEventListener("drop", onDrop);
  };
}

export interface TerminalInputBatcherOptions {
  readonly batchMs?: number;
  readonly maxBatchChars?: number;
}

/**
 * Coalesces bursts of typed printable terminal keys while enforcing a strict flush barrier around
 * Ctrl+C (0x03) and other control/escape inputs.
 */
export class TerminalInputBatcher {
  private readonly emit: (data: string) => void;
  private readonly batchMs: number;
  private readonly maxBatchChars: number;
  private pending = "";
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(emit: (data: string) => void, options?: TerminalInputBatcherOptions) {
    this.emit = emit;
    this.batchMs = Math.max(0, options?.batchMs ?? 0);
    this.maxBatchChars = Math.max(1, options?.maxBatchChars ?? DEFAULT_MAX_BATCH_CHARS);
  }

  push(data: string): void {
    if (data.length === 0) return;
    if (data.includes(TERMINAL_CTRL_C)) {
      for (const segment of splitCtrlCBarrier(data)) {
        this.flush();
        this.emit(segment);
      }
      return;
    }
    if (!isBatchableTerminalInput(data) || this.batchMs <= 0) {
      this.flush();
      this.emit(data);
      return;
    }
    this.pending += data;
    if (this.pending.length >= this.maxBatchChars) {
      this.flush();
      return;
    }
    if (this.timer === null) {
      this.timer = globalThis.setTimeout(() => {
        this.timer = null;
        this.flush();
      }, this.batchMs);
    }
  }

  flush(): void {
    if (this.timer !== null) {
      globalThis.clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.pending.length === 0) return;
    const chunk = this.pending;
    this.pending = "";
    this.emit(chunk);
  }

  clear(): void {
    if (this.timer !== null) {
      globalThis.clearTimeout(this.timer);
      this.timer = null;
    }
    this.pending = "";
  }

  hasPending(): boolean {
    return this.pending.length > 0;
  }
}
