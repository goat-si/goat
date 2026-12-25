import { afterEach, describe, expect, it, vi } from "vitest";
import {
  applyTerminalAttachStreamEvent,
  DEFAULT_MAX_TERMINAL_BUFFER_BYTES,
  INITIAL_TERMINAL_OUTPUT_CURSOR,
  nextTerminalAttachSeedState,
  readTerminalOutputUpdate,
  terminalOutputText,
  type TerminalBufferState,
} from "@goat2/client/runtime/state/terminalSession";

import {
  terminalPromptNavigationData,
  writeTerminalOutputUpdate,
} from "../../components/ThreadTerminalDrawer";
import { GHOSTTY_CELL_WIDE, GhosttyTerminalCore, ghosttyCellText } from "./core";
import type { GhosttyRuntime } from "./runtime";
import { terminalNavigationShortcutData } from "../../keybindings";

vi.mock("./vendor/ghostty-vt.wasm?url", async () => ({
  default: (await import("./vendor/ghostty-vt.wasm?inline")).default,
}));
vi.mock("./vendor/ghostty-write-pty.wasm?url&no-inline", async () => ({
  default: (await import("./vendor/ghostty-write-pty.wasm?inline")).default,
}));

/** The WASM instance of one terminal. */
function runtimeOf(core: GhosttyTerminalCore): GhosttyRuntime {
  return (core as unknown as { runtime: GhosttyRuntime }).runtime;
}

function codepointView(codepoints: ReadonlyArray<number>): DataView {
  const view = new DataView(new ArrayBuffer(codepoints.length * 4));
  codepoints.forEach((codepoint, index) => view.setUint32(index * 4, codepoint, true));
  return view;
}

describe("ghosttyCellText", () => {
  it("converts oversized grapheme clusters without hitting engine spread limits", () => {
    const graphemeLength = 130_000;
    const view = new DataView(new ArrayBuffer(graphemeLength * 4));
    for (let index = 0; index < graphemeLength; index += 1) {
      view.setUint32(index * 4, index === 0 ? "a".codePointAt(0)! : 0x301, true);
    }
    const text = ghosttyCellText(view, graphemeLength);
    expect(text.length).toBe(graphemeLength);
    expect(text.codePointAt(0)).toBe("a".codePointAt(0));
    expect(text.codePointAt(1)).toBe(0x301);
    expect(text.codePointAt(graphemeLength - 1)).toBe(0x301);
  });

  // regression: #7809 oversized terminal graphemes crashed rendering
  it("converts small clusters including astral codepoints", () => {
    const text = ghosttyCellText(codepointView([0x1f642, 0x20e3]), 2);
    expect([...text]).toEqual(["\u{1F642}", "\u{20E3}"]);
  });
});

describe("GhosttyTerminalCore snapshots", () => {
  const cores = new Set<GhosttyTerminalCore>();

  async function createCore(onData: (data: string) => void = () => {}) {
    const core = await GhosttyTerminalCore.create(
      12,
      3,
      8,
      16,
      {
        foreground: { r: 255, g: 255, b: 255 },
        background: { r: 0, g: 0, b: 0 },
        cursor: { r: 255, g: 255, b: 255 },
      },
      onData,
    );
    cores.add(core);
    return core;
  }

  function createSession(history: string) {
    return applyTerminalAttachStreamEvent(nextTerminalAttachSeedState(), {
      type: "snapshot",
      snapshot: {
        threadId: "terminal-stream-test",
        terminalId: "term-1",
        cwd: "/repo",
        worktreePath: null,
        status: "running",
        pid: 123,
        history,
        exitCode: null,
        exitSignal: null,
        label: "Terminal",
        updatedAt: "2026-09-04T00:00:00.000Z",
      },
    });
  }

  function append(state: TerminalBufferState, data: string) {
    return applyTerminalAttachStreamEvent(state, {
      type: "output",
      threadId: "terminal-stream-test",
      terminalId: "term-1",
      data,
    });
  }

  afterEach(() => {
    for (const core of cores) core.dispose();
    cores.clear();
    vi.restoreAllMocks();
  });

  it("reuses one cell for the same plain letter and keeps every styled cell its own", async () => {
    const core = await createCore();
    core.write("aa \x1b[31ma\x1b[0m\x1b[1ma\x1b[0m\x1b[4ma\x1b[0m\x1b[2ma\x1b[0m\x1b[7ma\x1b[0m\r\na한é");
    const first = core.snapshot();
    const [row, next] = [first.rowData[0]!.cells, first.rowData[1]!.cells];
    expect(row[1]).toBe(row[0]);
    expect(next[0]).toBe(row[0]);
    expect(row[3]).not.toBe(row[0]);
    expect(row[4]).toMatchObject({ text: "a", bold: true });
    expect(row[5]).toMatchObject({ text: "a", underline: true });
    expect(row[6]!.foreground).not.toEqual(row[0]!.foreground);
    expect(row[7]).toMatchObject({ foreground: row[0]!.background, background: row[0]!.foreground });
    expect(next[1]!.text).toBe("한");
    expect(next[2]!.wide).toBe(GHOSTTY_CELL_WIDE.spacerTail);
    expect(next[3]!.text).toBe("é");
    core.selectAll();
    expect(core.snapshot().rowData[0]!.cells[0]).toMatchObject({ text: "a", selected: true });
    core.clearSelection();
    core.setTheme({ foreground: { r: 1, g: 2, b: 3 }, background: { r: 4, g: 5, b: 6 }, cursor: { r: 1, g: 2, b: 3 } });
    expect(core.snapshot().rowData[0]!.cells[0]).toMatchObject({ foreground: { r: 1, g: 2, b: 3 }, background: { r: 4, g: 5, b: 6 } });
    expect(row[0]!.foreground).toEqual({ r: 255, g: 255, b: 255 });
  });

  it("writes any amount of output without a new allocation, also when the instance is full", async () => {
    const core = await createCore();
    const alloc = vi.spyOn(runtimeOf(core), "allocUninitialized").mockImplementation(() => {
      throw new Error("the instance is full");
    });
    core.write("x".repeat(100_000) + "\r\n한글 end");
    core.write(new TextEncoder().encode("y".repeat(20_000) + "\r\nbytes"));
    expect(alloc).not.toHaveBeenCalled();
    alloc.mockRestore();
    expect(core.snapshot().rowData.map((row) => row.text)).toContain("bytes");
  });

  it.each([
    { key: "ArrowLeft", expected: "\x1b[1;5D" },
    { key: "ArrowRight", expected: "\x1b[1;5C" },
  ])("sends Ctrl+$key as a modified arrow instead of Alt+B/F", async ({ key, expected }) => {
    const core = await createCore();
    const event = {
      code: key,
      key,
      repeat: false,
      shiftKey: false,
      ctrlKey: true,
      altKey: false,
      metaKey: false,
      isComposing: false,
      getModifierState: () => false,
    } as unknown as KeyboardEvent;

    expect(terminalNavigationShortcutData(event, "Win32") ?? core.encodeKey(event)).toBe(expected);
  });

  it("keeps a leading U+FEFF in an unbracketed paste", async () => {
    const core = await createCore();
    core.write("\x1b[?2004l");

    expect(core.encodePaste("\ufeffsample")).toBe("\ufeffsample");
  });

  it.each([
    { name: "Option+Left", key: "ArrowLeft", altKey: true, prompt: "\x1bb", app: "\x1b[1;3D" },
    { name: "Cmd+Right", key: "ArrowRight", metaKey: true, prompt: "\x05", app: "\x1b[1;9C" },
  ])(
    "moves the shell prompt on $name but leaves it to full-screen apps",
    async ({ key, altKey = false, metaKey = false, prompt, app }) => {
      const core = await createCore();
      const event = {
        code: key,
        key,
        repeat: false,
        shiftKey: false,
        ctrlKey: false,
        altKey,
        metaKey,
        isComposing: false,
        getModifierState: () => false,
      } as unknown as KeyboardEvent;
      const send = () =>
        terminalPromptNavigationData(core, event, "MacIntel") ?? core.encodeKey(event);

      expect(send()).toBe(prompt);
      core.write("\x1b[?1049h");
      expect(send()).toBe(app);
      core.write("\x1b[?1049l");
      expect(send()).toBe(prompt);
    },
  );

  it.each([
    { code: "", key: "Backspace", expected: "\x7f" },
    { code: "Unidentified", key: "Backspace", expected: "\x7f" },
    { code: "Backspace", key: "Backspace", expected: "\x7f" },
    { code: "Delete", key: "Backspace", expected: "\x1b[3~" },
    { code: "", key: "a", expected: "a" },
    { code: "", key: "Unidentified", expected: "" },
  ])("encodes key $key with physical code '$code'", async ({ code, key, expected }) => {
    const core = await createCore();
    const event = {
      code,
      key,
      repeat: false,
      shiftKey: false,
      ctrlKey: false,
      altKey: false,
      metaKey: false,
      isComposing: false,
      getModifierState: () => false,
    } as unknown as KeyboardEvent;

    expect(core.encodeKey(event)).toBe(expected);
  });

  it.each(["", "\x1b[>1u"])("encodes macOS Option text with keyboard mode %j", async (mode) => {
    using _platform = vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    const core = await createCore();
    core.write(mode);
    const option = {
      code: "KeyL",
      key: "@",
      repeat: false,
      shiftKey: false,
      ctrlKey: false,
      altKey: true,
      metaKey: false,
      isComposing: false,
      getModifierState: () => false,
    } as unknown as KeyboardEvent;

    expect(core.encodeKey(option)).toBe("@");
    expect(core.encodeKey({ ...option, code: "KeyA", key: "Å", shiftKey: true })).toBe("Å");
  });

  it("preserves styles, wide cells, and selection after shared memory grows", async () => {
    const core = await createCore();
    const runtime = runtimeOf(core);
    const grapheme = `e${"\u0301".repeat(64)}`;
    core.write(`\x1b[1;3;4;8;9;53;38;2;123;45;67;48;2;9;8;7m${grapheme}\x1b[0m界🙂`);
    const cells = core.snapshot().rowData[0]!.cells;
    expect(cells[0]).toEqual({
      text: grapheme,
      wide: 0,
      foreground: { r: 123, g: 45, b: 67 },
      background: { r: 9, g: 8, b: 7 },
      bold: true,
      italic: true,
      invisible: true,
      strikethrough: true,
      overline: true,
      underline: true,
      selected: false,
    });
    expect(cells.slice(1, 5).map(({ text, wide }) => ({ text, wide }))).toEqual([
      { text: "界", wide: 0 },
      { text: "", wide: GHOSTTY_CELL_WIDE.spacerTail },
      { text: "🙂", wide: 0 },
      { text: "", wide: GHOSTTY_CELL_WIDE.spacerTail },
    ]);

    runtime.memory.grow(1);
    core.setSelection({ x: 0, y: 0 }, { x: 2, y: 0 });
    expect(core.snapshot().rowData[0]!.cells[0]).toEqual({ ...cells[0], selected: true });
    core.clearSelection();
    expect(core.snapshot().rowData[0]!.cells[0]).toEqual(cells[0]);

    core.resetAndWrite("\x1b[2;7;38;2;40;100;200;48;2;12;34;56mC\x1b[0m");
    expect(core.snapshot().rowData[0]!.cells[0]).toMatchObject({
      text: "C",
      foreground: { r: 22, g: 59, b: 112 },
      background: { r: 40, g: 100, b: 200 },
      bold: false,
      underline: false,
      selected: false,
    });
  });

  it("resolves foreground and background independently without retaining prior cell colors", async () => {
    const core = await createCore();
    core.write(
      "\x1b[38;2;123;45;67mF\x1b[39;48;2;9;8;7mB\x1b[0mD\x1b[38;2;12;34;56;48;2;78;90;123mC\x1b[0mE",
    );
    expect(
      core
        .snapshot()
        .rowData[0]!.cells.slice(0, 6)
        .map(({ text, foreground, background }) => ({ text, foreground, background })),
    ).toEqual([
      { text: "F", foreground: { r: 123, g: 45, b: 67 }, background: { r: 0, g: 0, b: 0 } },
      { text: "B", foreground: { r: 255, g: 255, b: 255 }, background: { r: 9, g: 8, b: 7 } },
      { text: "D", foreground: { r: 255, g: 255, b: 255 }, background: { r: 0, g: 0, b: 0 } },
      { text: "C", foreground: { r: 12, g: 34, b: 56 }, background: { r: 78, g: 90, b: 123 } },
      { text: "E", foreground: { r: 255, g: 255, b: 255 }, background: { r: 0, g: 0, b: 0 } },
      { text: "", foreground: { r: 255, g: 255, b: 255 }, background: { r: 0, g: 0, b: 0 } },
    ]);
  });

  it("paints ANSI colors from the theme palette and repaints them on theme change", async () => {
    const core = await createCore();
    const theme = {
      foreground: { r: 255, g: 255, b: 255 },
      background: { r: 0, g: 0, b: 0 },
      cursor: { r: 255, g: 255, b: 255 },
    };
    const palette = Array.from({ length: 16 }, (_, index) => ({ r: index, g: 1, b: 2 }));
    core.write("\x1b[31mR\x1b[38;5;196mX\x1b[0m");
    core.setTheme({ ...theme, palette });
    let cells = core.snapshot().rowData[0]!.cells;
    expect(cells[0]!.foreground).toEqual({ r: 1, g: 1, b: 2 });
    expect(cells[1]!.foreground).toEqual({ r: 255, g: 0, b: 0 });

    core.setTheme({ ...theme, palette: palette.map((color) => ({ ...color, g: 9 })) });
    cells = core.snapshot().rowData[0]!.cells;
    expect(cells[0]!.foreground).toEqual({ r: 1, g: 9, b: 2 });
    expect(cells[1]!.foreground).toEqual({ r: 255, g: 0, b: 0 });
  });

  it("preserves Unicode and split ANSI parser state across batched renderer reads", async () => {
    const [core, reference] = await Promise.all([createCore(), createCore()]);
    let state = createSession("");
    const first = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR);
    writeTerminalOutputUpdate(core, first);
    let cursor = first.cursor;
    const reset = vi.spyOn(core, "resetAndWrite");
    const inputs = [
      `${"a".repeat(16_383)}🙂`,
      "\x1b[3",
      "1m",
      "e",
      "\u0301界🙂",
      "\x1b[0",
      "m\r\n",
      "\x1b]8;;https://exa.test\x1b",
      "\\link",
      "\x1b]8;;\x1b",
      "\\\x1b[?1049h",
      "alternate",
      "\x1b[?1049l",
      "\r\nend",
    ];
    let received = "";
    for (const [index, data] of inputs.entries()) {
      state = append(state, data);
      if (index % 3 !== 0 && index !== inputs.length - 1) continue;
      const update = readTerminalOutputUpdate(state.output, cursor);
      if (update.type !== "append") throw new Error(`Expected append, received ${update.type}`);
      received += update.data;
      writeTerminalOutputUpdate(core, update);
      cursor = update.cursor;
    }

    reference.write(inputs.join(""));
    expect(received).toBe(inputs.join(""));
    expect(reset).not.toHaveBeenCalled();
    expect(core.snapshot()).toEqual(reference.snapshot());
  });

  it("answers an OSC 11 background query with the theme background", async () => {
    const replies: string[] = [];
    const core = await createCore((data) => replies.push(data));
    core.setTheme({
      foreground: { r: 0, g: 0, b: 0 },
      background: { r: 255, g: 255, b: 255 },
      cursor: { r: 0, g: 0, b: 0 },
    });
    core.write("ordinary output");
    expect(replies).toEqual([]);
    core.write("\x1b]11;?\x1b\\");
    expect(replies).toHaveLength(1);
    expect(replies.join("")).toMatch(/^\x1b\]11;rgb:ffff\/ffff\/ffff(\x07|\x1b\\)$/);
  });

  it("answers a live VT query when batched reads cross a chunk compaction", async () => {
    const replies: string[] = [];
    const core = await createCore((data) => replies.push(data));
    core.write("\x1b[5n");
    expect(replies).toEqual(["\x1b[0n"]);
    replies.length = 0;

    let state = createSession("");
    const initial = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR);
    writeTerminalOutputUpdate(core, initial);
    let cursor = initial.cursor;
    for (let index = 0; index < 1000; index += 1) {
      state = append(state, "x");
      const update = readTerminalOutputUpdate(state.output, cursor);
      writeTerminalOutputUpdate(core, update);
      cursor = update.cursor;
    }
    for (let index = 0; index < 24; index += 1) state = append(state, "x");
    state = append(state, "\x1b[5n");
    const update = readTerminalOutputUpdate(state.output, cursor);
    writeTerminalOutputUpdate(core, update);

    expect({ type: update.type, replies }).toEqual({ type: "append", replies: ["\x1b[0n"] });
  });

  it("recovers a lagging renderer once from bounded output and resumes appending", async () => {
    const [core, reference] = await Promise.all([createCore(), createCore()]);
    let state = createSession("\x1b[31mold");
    const initial = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR);
    writeTerminalOutputUpdate(core, initial);
    const reset = vi.spyOn(core, "resetAndWrite");
    const data = "line\r\n".repeat(8192);
    for (let index = 0; index < 16; index += 1) state = append(state, data);

    const recovery = readTerminalOutputUpdate(state.output, initial.cursor);
    if (recovery.type !== "reset") throw new Error(`Expected reset, received ${recovery.type}`);
    expect(new TextEncoder().encode(recovery.data).byteLength).toBe(
      DEFAULT_MAX_TERMINAL_BUFFER_BYTES,
    );
    writeTerminalOutputUpdate(core, recovery);
    reference.resetAndWrite(recovery.data);
    expect(core.snapshot()).toEqual(reference.snapshot());

    state = append(state, "\r\nlatest");
    const next = readTerminalOutputUpdate(state.output, recovery.cursor);
    expect(next.type).toBe("append");
    writeTerminalOutputUpdate(core, next);
    reference.write("\r\nlatest");
    expect(reset).toHaveBeenCalledTimes(1);
    expect(core.snapshot()).toEqual(reference.snapshot());
  });

  it("replays the latest retained output when WASM arrives after several events", async () => {
    const pendingCore = createCore();
    let state = createSession("before");
    state = append(state, "\r\nduring ");
    state = append(state, "🙂 load");
    const core = await pendingCore;
    const first = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR);
    writeTerminalOutputUpdate(core, first);
    const reference = await createCore();
    reference.resetAndWrite(terminalOutputText(state.output));
    const reset = vi.spyOn(core, "resetAndWrite");

    state = append(state, "\r\nafter");
    const next = readTerminalOutputUpdate(state.output, first.cursor);
    expect(next).toMatchObject({ type: "append", data: "\r\nafter" });
    writeTerminalOutputUpdate(core, next);
    reference.write("\r\nafter");
    expect(reset).not.toHaveBeenCalled();
    expect(core.snapshot()).toEqual(reference.snapshot());
  });

  it("drops stale text in real Ghostty for a repeated snapshot, clear, restart, and a fresh attach", async () => {
    const [core, reference] = await Promise.all([createCore(), createCore()]);
    let state = createSession("hello");
    const initial = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR);
    writeTerminalOutputUpdate(core, initial);
    let cursor = initial.cursor;

    const snapshot = {
      threadId: "terminal-stream-test",
      terminalId: "term-1",
      cwd: "/repo",
      worktreePath: null,
      status: "running" as const,
      pid: 456,
      history: "hello",
      exitCode: null,
      exitSignal: null,
      label: "Terminal",
      updatedAt: "2026-09-04T00:00:01.000Z",
    };
    const events = [
      { type: "snapshot", snapshot },
      { type: "cleared", threadId: snapshot.threadId, terminalId: snapshot.terminalId },
      { type: "restarted", threadId: snapshot.threadId, terminalId: snapshot.terminalId, snapshot },
    ] as const;
    for (const event of events) {
      core.write("\r\nstale local text");
      state = applyTerminalAttachStreamEvent(state, event);
      const update = readTerminalOutputUpdate(state.output, cursor);
      expect(update.type).toBe(event.type === "cleared" ? "append" : "reset");
      writeTerminalOutputUpdate(core, update);
      cursor = update.cursor;
      reference.resetAndWrite(event.type === "cleared" ? "" : "hello");
      expect(core.snapshot()).toEqual(reference.snapshot());
    }

    core.write("\r\nstale local text");
    state = createSession("hello");
    const reattached = readTerminalOutputUpdate(state.output, cursor);
    expect(reattached.type).toBe("reset");
    writeTerminalOutputUpdate(core, reattached);
    reference.resetAndWrite("hello");
    expect(core.snapshot()).toEqual(reference.snapshot());
  });

  it("keeps a running program's screen and input modes when its history is cleared", async () => {
    const replies: string[] = [];
    const core = await createCore((data) => replies.push(data));
    const modes = () => {
      replies.length = 0;
      core.write("\x1b[?u");
      return {
        alternateScreen: core.isAlternateScreen(),
        applicationCursorKeys: core.isApplicationCursorKeys(),
        mouseTracking: core.isMouseTracking(),
        kittyFlags: replies.join(""),
      };
    };
    let state = createSession("\x1b[?1049h\x1b[>7u\x1b[?1;1000;1006h");
    const initial = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR);
    writeTerminalOutputUpdate(core, initial);
    const live = modes();
    expect(live).toEqual({
      alternateScreen: true,
      applicationCursorKeys: true,
      mouseTracking: true,
      kittyFlags: "\x1b[?7u",
    });

    state = applyTerminalAttachStreamEvent(state, {
      type: "cleared",
      threadId: "terminal-stream-test",
      terminalId: "term-1",
    });
    writeTerminalOutputUpdate(core, readTerminalOutputUpdate(state.output, initial.cursor));

    expect(modes()).toEqual(live);
  });
});

describe("GhosttyTerminalCore scrollback", () => {
  it("retains thousands of rows of scrollback", async () => {
    const core = await GhosttyTerminalCore.create(
      80,
      10,
      8,
      16,
      {
        foreground: { r: 255, g: 255, b: 255 },
        background: { r: 0, g: 0, b: 0 },
        cursor: { r: 255, g: 255, b: 255 },
      },
      () => {},
    );
    try {
      core.write(Array.from({ length: 1_200 }, (_, index) => `${index}\r\n`).join(""));
      const scrollbar = core.scrollbarState();
      // max_scrollback is a byte budget in the pinned ABI, not a row count.
      expect(scrollbar!.total - scrollbar!.len).toBeGreaterThan(1_000);
    } finally {
      core.dispose();
    }
  });
});

describe("GhosttyTerminalCore scratch reuse & fast paths", () => {
  it("reuses WASM scratch storage across steady-state writes, input, scroll, point mapping, and selection queries", async () => {
    const core = await GhosttyTerminalCore.create(
      40,
      10,
      8,
      16,
      {
        foreground: { r: 255, g: 255, b: 255 },
        background: { r: 0, g: 0, b: 0 },
        cursor: { r: 255, g: 255, b: 255 },
      },
      () => {},
    );
    try {
      const runtime = runtimeOf(core);
      core.write("hello world\r\n".repeat(15));
      core.write("\x1b[?1000;1004;1006;2004h");
      core.snapshot();

      const allocSpy = vi.spyOn(runtime, "alloc");
      const freeSpy = vi.spyOn(runtime, "free");
      const callSpy = vi.spyOn(runtime, "call");

      core.write("short output\r\n");
      core.write(new TextEncoder().encode("short bytes"));
      const keyEvent = {
        code: "KeyA",
        key: "a",
        repeat: false,
        shiftKey: false,
        ctrlKey: false,
        altKey: false,
        metaKey: false,
        isComposing: false,
        getModifierState: () => false,
      } as unknown as KeyboardEvent;
      expect(core.encodeKey(keyEvent)).toBe("a");
      expect(core.encodeKey(keyEvent, "release")).toBe("");
      expect(core.encodeFocus(true)).toBe("\x1b[I");
      expect(core.encodeFocus(false)).toBe("\x1b[O");
      expect(core.encodePaste("hello paste")).toBe("\x1b[200~hello paste\x1b[201~");
      expect(
        core.encodeMouse({
          action: "press",
          button: 1,
          mods: 0,
          x: 12,
          y: 20,
          screenWidth: 320,
          screenHeight: 160,
          cellWidth: 8,
          cellHeight: 16,
          paddingLeft: 4,
          paddingRight: 4,
          paddingTop: 4,
          paddingBottom: 4,
          anyButtonPressed: true,
        }),
      ).toContain("\x1b[<");
      core.scroll(-2);
      core.scrollToBottom();
      const screenPt = core.viewportPointToScreen(0, 0);
      expect(screenPt).not.toBeNull();
      expect(core.screenPointToViewport(screenPt!.x, screenPt!.y)).toEqual({ x: 0, y: 0 });
      core.setSelection({ x: 0, y: 0 }, { x: 4, y: 0 });
      expect(core.selectionRange()).not.toBeNull();
      expect(core.hasSelection()).toBe(true);
      core.clearSelection();
      expect(core.hasSelection()).toBe(false);

      const wasmAllocCalls = callSpy.mock.calls.filter(
        ([name]) => name === "ghostty_wasm_alloc_u8_array" || name === "ghostty_wasm_alloc_usize",
      );
      expect(allocSpy).not.toHaveBeenCalled();
      expect(freeSpy).not.toHaveBeenCalled();
      expect(wasmAllocCalls).toEqual([]);
    } finally {
      core.dispose();
    }
  });

  it("checks selection presence without decoding text and distinguishes empty-cell selections", async () => {
    const core = await GhosttyTerminalCore.create(
      40,
      10,
      8,
      16,
      {
        foreground: { r: 255, g: 255, b: 255 },
        background: { r: 0, g: 0, b: 0 },
        cursor: { r: 255, g: 255, b: 255 },
      },
      () => {},
    );
    try {
      core.write("hello");
      expect(core.hasSelection()).toBe(false);

      // Selecting empty trailing cells has a range but zero formatted text.
      core.setSelection({ x: 10, y: 0 }, { x: 15, y: 0 });
      expect(core.hasSelection()).toBe(false);

      core.setSelection({ x: 0, y: 0 }, { x: 4, y: 0 });
      const textSpy = vi.spyOn(core, "selectionText");
      expect(core.hasSelection()).toBe(true);
      expect(textSpy).not.toHaveBeenCalled();
    } finally {
      core.dispose();
    }
  });

  it("skips key-encoder WASM calls on release when Kitty report-event-types is disabled", async () => {
    const core = await GhosttyTerminalCore.create(
      40,
      10,
      8,
      16,
      {
        foreground: { r: 255, g: 255, b: 255 },
        background: { r: 0, g: 0, b: 0 },
        cursor: { r: 255, g: 255, b: 255 },
      },
      () => {},
    );
    try {
      const runtime = runtimeOf(core);
      const keyEvent = {
        code: "KeyA",
        key: "a",
        repeat: false,
        shiftKey: false,
        ctrlKey: false,
        altKey: false,
        metaKey: false,
        isComposing: false,
        getModifierState: () => false,
      } as unknown as KeyboardEvent;

      const callSpy = vi.spyOn(runtime, "call");
      expect(core.encodeKey(keyEvent, "release")).toBe("");
      expect(callSpy.mock.calls.some(([name]) => name === "ghostty_key_encoder_encode")).toBe(false);

      // Enable Kitty report-event-types (flag bit 2) and verify release encoding still works.
      core.write("\x1b[>11u");
      callSpy.mockClear();
      expect(core.encodeKey(keyEvent, "release")).toBe("\x1b[97;1:3u");
      expect(callSpy.mock.calls.some(([name]) => name === "ghostty_key_encoder_encode")).toBe(true);
    } finally {
      core.dispose();
    }
  });

  it("avoids allocating a throwaway empty grid before full-refresh snapshot reads", async () => {
    const core = await GhosttyTerminalCore.create(
      20,
      5,
      8,
      16,
      {
        foreground: { r: 255, g: 255, b: 255 },
        background: { r: 0, g: 0, b: 0 },
        cursor: { r: 255, g: 255, b: 255 },
      },
      () => {},
    );
    try {
      const emptyCellSpy = vi.spyOn(
        core as unknown as { emptyCell: () => unknown },
        "emptyCell",
      );
      core.resetAndWrite("line 1\r\nline 2");
      const snap = core.snapshot();
      expect(snap.rowData[0]?.text).toBe("line 1");
      expect(snap.rowData[1]?.text).toBe("line 2");
      expect(emptyCellSpy).not.toHaveBeenCalled();
    } finally {
      core.dispose();
    }
  });
});
