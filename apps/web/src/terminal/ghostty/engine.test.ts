import { describe, expect, it, vi } from "vitest";
import { createHarness, key } from "./test/surfaceHarness";
import { GhosttyTerminalCore } from "./core";

const decodeChunk = (data: string | Uint8Array | undefined): string =>
  typeof data === "string" ? data : data ? new TextDecoder().decode(data) : "";

const chunkByteLength = (data: string | Uint8Array | undefined): number =>
  typeof data === "string" ? new TextEncoder().encode(data).byteLength : (data?.byteLength ?? 0);

describe("terminal presentation and scheduling", () => {
  it("has no cursor tick, idle draw, or hidden document draw", async () => {
    const h = createHarness();
    const s = await h.create();
    s.focus();
    h.flushFrame();
    vi.advanceTimersByTime(151);
    expect(vi.getTimerCount()).toBe(0);
    h.snapshot.mockClear();
    vi.advanceTimersByTime(2_000);
    h.flushFrame();
    expect(h.snapshot).not.toHaveBeenCalled();
    Object.assign(document, { hidden: true });
    document.dispatchEvent(new Event("visibilitychange"));
    s.write("hidden");
    h.flushFrame();
    expect(h.snapshot).not.toHaveBeenCalled();
    Object.assign(document, { hidden: false });
    document.dispatchEvent(new Event("visibilitychange"));
    h.flushFrame();
    expect(h.snapshot).toHaveBeenCalledTimes(1);
    expect(h.renderedSnapshot.rowData[0]?.text).toContain("hidden");
  });

  it("applies idle output immediately, bounds a flood and accepts input between frames", async () => {
    const h = createHarness();
    const s = await h.create({ beforeKey: () => true });
    const writes = vi.spyOn(GhosttyTerminalCore.prototype, "write");
    s.write("a");
    expect(writes).toHaveBeenCalledWith(expect.any(Uint8Array), undefined);
    expect(decodeChunk(writes.mock.calls[0]?.[0])).toBe("a");
    const flood = "한🙂".repeat(12000);
    s.write(flood);
    const text = () => writes.mock.calls.map(([data]) => decodeChunk(data)).join("");
    expect(new TextEncoder().encode(text()).length).toBeLessThanOrEqual(16384);
    key(s, "d", "KeyD", { ctrlKey: true });
    expect(h.onData).toHaveBeenCalledWith("\x04");
    for (let i = 0; i < 10; i++) h.flushFrame();
    expect(text()).toBe("a" + flood);
    expect(h.frames.size).toBe(0);
  });

  it("never paints part of a synchronized group split across many budgets", async () => {
    const h = createHarness();
    const s = await h.create();
    h.snapshot.mockClear();
    s.write("\x1b[?2026h" + "a".repeat(90000) + "\r\ncomplete\x1b[?2026l");
    h.flushFrame();
    vi.advanceTimersByTime(550);
    expect(h.snapshot).not.toHaveBeenCalled();
    for (let i = 0; i < 9; i++) h.flushFrame();
    expect(h.snapshot).toHaveBeenCalledTimes(1);
    expect(h.renderedSnapshot.rowData.at(-1)?.text).toContain("complete");
  });

  it("catches up quietly when hidden and drops old queued output on reset", async () => {
    const h = createHarness();
    const s = await h.create({ visible: false });
    const writes = vi.spyOn(GhosttyTerminalCore.prototype, "write");
    s.write("b".repeat(600000) + "\r\nlast");
    expect(chunkByteLength(writes.mock.calls[0]?.[0])).toBeLessThanOrEqual(16384);
    vi.advanceTimersByTime(1000);
    expect(h.frames.size).toBe(0);
    expect(h.snapshot).not.toHaveBeenCalled();
    s.setVisible(true);
    h.flushFrame();
    expect(h.snapshot).toHaveBeenCalledTimes(1);
    expect(h.renderedSnapshot.rowData.at(-1)?.text).toContain("last");
    s.write("q".repeat(80000));
    s.resetAndWrite("fresh");
    for (let i = 0; i < 8; i++) h.flushFrame();
    expect(h.renderedSnapshot.rowData[0]?.text.trim()).toBe("fresh");
  });

  it("holds the old bitmap at its painted size while a synchronized group is open", async () => {
    const h = createHarness();
    const s = await h.create();
    s.write("\x1b[?2026h");
    h.mount.clientWidth += 40;
    s.fit();
    expect(s.canvas.style.width).toBe("168px");
    s.write("\x1b[?2026l");
    h.flushFrame();
    expect(s.canvas.style.width).toBe("208px");
  });

  it("uses the physical position for Korean Ctrl but leaves active composition alone", async () => {
    const h = createHarness();
    const s = await h.create({ beforeKey: () => true });
    for (const [letter, jamo] of [
      ..."ㅁㅠㅊㅇㄷㄹㅎㅗㅑㅓㅏㅣㅡㅜㅐㅔㅂㄱㄴㅅㅕㅍㅈㅌㅛㅋ",
    ].entries()) {
      key(s, jamo, "Key" + String.fromCharCode(65 + letter), { ctrlKey: true });
    }
    key(s, "ㅊ", "KeyC", { ctrlKey: true, isComposing: true });
    expect(h.onData.mock.calls.flat()).toEqual(
      Array.from({ length: 26 }, (_, i) => String.fromCharCode(i + 1)),
    );
  });
});

it("finishes hidden backlog in capped bursts without presenting intermediate frames", async () => {
  const h = createHarness();
  const s = await h.create({ visible: false });
  const write = vi.spyOn(GhosttyTerminalCore.prototype, "write");
  const stream = "a".repeat(900000) + "\r\nreturned";
  s.write(stream);
  s.setVisible(true);
  expect(h.snapshot).not.toHaveBeenCalled();
  for (let i = 0; i < 6; i++) h.flushFrame();
  expect(h.snapshot).toHaveBeenCalledTimes(1);
  expect(h.renderedSnapshot.rowData.at(-1)?.text).toContain("returned");
  expect(Math.max(...write.mock.calls.map(([part]) => chunkByteLength(part)))).toBe(256 * 1024);
  expect(write.mock.calls.map(([part]) => decodeChunk(part)).join("")).toBe(stream);
});

it("preserves the watchdog for a genuinely unfinished group", async () => {
  const h = createHarness();
  const s = await h.create();
  h.snapshot.mockClear();
  s.write("\x1b[?2026hwaiting");
  vi.advanceTimersByTime(999);
  expect(h.snapshot).not.toHaveBeenCalled();
  vi.advanceTimersByTime(1);
  expect(h.renderedSnapshot.rowData[0]?.text).toContain("waiting");
});

it("does not re-map another layout, AltGr, Meta or composing key events", async () => {
  const { hangulControl } = await import("./hangulKeys");
  for (const overrides of [
    { key: "ç" },
    { code: "Digit1" },
    { altKey: true },
    { metaKey: true },
    { isComposing: true },
    { ctrlKey: false },
  ]) {
    const event = {
      code: "KeyC",
      key: "ㅊ",
      ctrlKey: true,
      altKey: false,
      metaKey: false,
      isComposing: false,
      ...overrides,
    };
    expect(hangulControl(event)).toBeNull();
  }
});

it("recognizes software drivers and distinguishes style-only row changes", async () => {
  const { softwareRenderer } = await import("./webglRenderer");
  const { hashRow, sameRow } = await import("./webglAtlas");
  for (const driver of [
    "ANGLE (SwiftShader)",
    "llvmpipe",
    "Mesa Intel",
    "software",
    "Basic Render Driver",
  ]) {
    expect(softwareRenderer(driver)).toBe(true);
  }
  expect(softwareRenderer("ANGLE (Apple M3)")).toBe(false);
  const h = createHarness();
  const s = await h.create();
  s.write("sample");
  h.flushFrame();
  const original = h.renderedSnapshot.rowData[0]!;
  const copy = { ...original, cells: original.cells.map((c) => ({ ...c })) };
  expect(hashRow(copy)).toBe(hashRow(original));
  expect(sameRow(copy, original)).toBe(true);
  copy.cells[0]!.selected = true;
  expect(hashRow(copy)).not.toBe(hashRow(original));
  expect(sameRow(copy, original)).toBe(false);
});

it("invalidates selected text changed by a deferred redraw", async () => {
  const h = createHarness();
  const s = await h.create();
  s.write("selected");
  h.flushFrame();
  h.pointer("pointerdown", 5, 1);
  h.pointer("pointermove", 61, 1);
  h.pointer("pointerup", 61, 0);
  expect(s.getSelection()).toBe("selected");
  s.write("\r".repeat(16384));
  s.write("replaced");
  expect(s.getSelection()).toBe("selected");
  h.flushFrame();
  expect(s.getSelection()).toBe("");
});

it("bounds a hidden backlog even when the timer is throttled", async () => {
  createHarness();
  const { OutputPacer } = await import("./outputPacer");
  let consumed = 0;
  const pacer = new OutputPacer(true, (data) => {
    consumed += data.length;
  });
  const chunk = "s".repeat(65536);
  try {
    for (let i = 0; i < 32; i++) pacer.write(chunk);
    expect(32 * chunk.length - consumed).toBeLessThanOrEqual(1024 * 1024);
  } finally {
    pacer.reset();
  }
});

it("keeps multi-byte Korean and emoji characters intact across the 16 KiB OutputPacer budget", async () => {
  const h = createHarness();
  const { OutputPacer } = await import("./outputPacer");
  const chunks: Uint8Array[] = [];
  const pacer = new OutputPacer(false, (data) => {
    chunks.push(data.slice());
  });
  const encoder = new TextEncoder();
  const strictDecoder = new TextDecoder("utf-8", { fatal: true });
  // Place a 3-byte '한' starting at byte 16383 and a 4-byte '🚀' straddling the next 16 KiB boundary.
  const payload = "a".repeat(16383) + "한" + "b".repeat(16380) + "🚀" + "end";
  try {
    pacer.write(encoder.encode(payload));
    for (let i = 0; i < 6; i += 1) h.flushFrame();
    expect(chunks.length).toBeGreaterThanOrEqual(3);
    // Every individual paced burst must be valid complete UTF-8 (no split lead/continuation bytes).
    const decoded = chunks.map((chunk) => strictDecoder.decode(chunk)).join("");
    expect(decoded).toBe(payload);
  } finally {
    pacer.reset();
  }
});

it("resends a grid while minimized without drawing", async () => {
  const h = createHarness();
  const onResize = vi.fn();
  const s = await h.create({ onResize });
  vi.advanceTimersByTime(150);
  onResize.mockClear();
  h.snapshot.mockClear();
  Object.assign(document, { hidden: true });
  document.dispatchEvent(new Event("visibilitychange"));
  s.resendSize();
  vi.advanceTimersByTime(150);
  expect(onResize).toHaveBeenCalledTimes(1);
  expect(h.snapshot).not.toHaveBeenCalled();
});

it("expires a stalled synchronized group after the pre-deadline backlog even under ongoing output", async () => {
  const h = createHarness();
  const s = await h.create();
  h.snapshot.mockClear();
  s.write("\x1b[?2026h" + "a".repeat(50000));
  vi.advanceTimersByTime(1_000);
  expect(h.snapshot).not.toHaveBeenCalled();
  for (let i = 0; i < 6; i++) {
    s.write("b".repeat(16384));
    h.flushFrame();
  }
  expect(h.snapshot).toHaveBeenCalled();
});
