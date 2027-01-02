import { afterEach, describe, expect, it, vi } from "vitest";
import {
  isBatchableTerminalInput,
  isInternalGoatDrag,
  splitCtrlCBarrier,
  stripDroppedTerminalNewlines,
  TERMINAL_CTRL_C,
  TERMINAL_INPUT_BATCH_MS,
  TerminalInputBatcher,
} from "./terminalInputBatcher";

afterEach(() => {
  vi.useRealTimers();
});

describe("TerminalInputBatcher", () => {
  it("coalesces adjacent printable keys and flushes Ctrl+C separately as a strict barrier", () => {
    vi.useFakeTimers();
    const emitted: string[] = [];
    const batcher = new TerminalInputBatcher((chunk) => emitted.push(chunk), {
      batchMs: TERMINAL_INPUT_BATCH_MS,
    });

    batcher.push("l");
    batcher.push("s");
    expect(emitted).toEqual([]);
    expect(batcher.hasPending()).toBe(true);

    // Ctrl+C flushes buffered printable keys first and emits 0x03 in its own call.
    batcher.push(TERMINAL_CTRL_C);
    expect(emitted).toEqual(["ls", "\x03"]);
    expect(batcher.hasPending()).toBe(false);

    // Printable keys after Ctrl+C start a fresh batch.
    batcher.push("p");
    batcher.push("w");
    batcher.push("d");
    expect(emitted).toEqual(["ls", "\x03"]);

    vi.advanceTimersByTime(TERMINAL_INPUT_BATCH_MS);
    expect(emitted).toEqual(["ls", "\x03", "pwd"]);
  });

  it("splits mixed chunks containing embedded Ctrl+C so 0x03 never rides with printable text", () => {
    const emitted: string[] = [];
    const batcher = new TerminalInputBatcher((chunk) => emitted.push(chunk), {
      batchMs: TERMINAL_INPUT_BATCH_MS,
    });

    batcher.push("a");
    batcher.push("bc\x03de\x03");
    expect(emitted).toEqual(["a", "bc", "\x03", "de", "\x03"]);
    expect(splitCtrlCBarrier("x\x03\x03y")).toEqual(["x", "\x03", "\x03", "y"]);
  });

  it("flushes buffered printable keys before control/escape inputs and drops buffered keys on clear()", () => {
    vi.useFakeTimers();
    const emitted: string[] = [];
    const batcher = new TerminalInputBatcher((chunk) => emitted.push(chunk), { batchMs: 4 });

    batcher.push("a");
    batcher.push("\r");
    expect(emitted).toEqual(["a", "\r"]);

    batcher.push("b");
    batcher.push("\x1b[A");
    expect(emitted).toEqual(["a", "\r", "b", "\x1b[A"]);

    batcher.push("c");
    batcher.clear();
    vi.advanceTimersByTime(10);
    expect(emitted).toEqual(["a", "\r", "b", "\x1b[A"]);
  });

  it("identifies printable vs control inputs", () => {
    expect(isBatchableTerminalInput("abc")).toBe(true);
    expect(isBatchableTerminalInput("한글")).toBe(true);
    expect(isBatchableTerminalInput("\x03")).toBe(false);
    expect(isBatchableTerminalInput("\r")).toBe(false);
    expect(isBatchableTerminalInput("\x1b[A")).toBe(false);
    expect(isBatchableTerminalInput("")).toBe(false);
  });
});

describe("stripDroppedTerminalNewlines", () => {
  it("omits trailing LF, CRLF, and CR runs while preserving internal newlines in multi-line snippets", () => {
    expect(stripDroppedTerminalNewlines("echo one\necho two\n")).toBe("echo one\necho two");
    expect(stripDroppedTerminalNewlines("echo one\r\necho two\r\n\r\n")).toBe(
      "echo one\r\necho two",
    );
    expect(stripDroppedTerminalNewlines("rm -rf /tmp/foo\r")).toBe("rm -rf /tmp/foo");
    expect(stripDroppedTerminalNewlines("\n\r\n")).toBe("");
    expect(stripDroppedTerminalNewlines("ls -la")).toBe("ls -la");
  });

  it("recognizes internal GOAT drag payloads so they are not hijacked by terminal drop", () => {
    expect(isInternalGoatDrag({ types: ["application/x-goat-thread-context", "text/plain"] })).toBe(
      true,
    );
    expect(
      isInternalGoatDrag({ types: ["application/x-goat2-composer-mention", "text/plain"] }),
    ).toBe(true);
    expect(isInternalGoatDrag({ types: ["text/plain"] })).toBe(false);
    expect(isInternalGoatDrag(null)).toBe(false);
  });
});
