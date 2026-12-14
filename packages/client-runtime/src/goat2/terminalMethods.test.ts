import { describe, expect, it } from "@effect/vitest";
import { TerminalCwdNotFoundError, TerminalSessionLookupError, WS_METHODS } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  attachGoat2Terminal,
  clearGoat2Terminal,
  closeGoat2Terminal,
  observeGoat2Terminal,
  openGoat2Terminal,
  registerGoat2TerminalMethods,
  resizeGoat2Terminal,
  restartGoat2Terminal,
  writeGoat2Terminal,
} from "./terminalMethods.ts";
import { makeGoat2Wire } from "./wire.ts";
import {
  applyTerminalAttachStreamEvent,
  EMPTY_TERMINAL_BUFFER_STATE,
  INITIAL_TERMINAL_OUTPUT_CURSOR,
  readTerminalOutputUpdate,
} from "../state/terminalSession.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
const scoped = <A, E>(
  fn: (host: ReturnType<typeof makeHostDouble>, wire: Wire) => Effect.Effect<A, E>,
  host = makeHostDouble(),
) =>
  Effect.scoped(
    Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* fn(host, wire);
    }),
  );

describe("GOAT 2 terminal methods", () => {
  it("routes every remote terminal frame to the owner", async () => {
    const host = makeHostDouble({
      command: (frame) => frame.type === "terminal_list"
        ? { type: "command_result", ok: true, value: { terminals: [] } }
        : frame.type === "terminal_open" || frame.type === "terminal_restart"
          ? { type: "command_result", ok: true, value: { terminal: { terminalId: "host-t", threadId: "thread", cwd: "/repo", argv: [], title: "shell", cols: 80, rows: 24, live: true } } }
          : { type: "command_result", ok: true },
      subscriptions: { subscribe_terminal: [{ type: "terminal_exited", terminalId: "host-t", reason: "exited", exitCode: 0 }] },
    });
    const threadId = "goat2-remote:node:thread";
    await run(scoped((_h, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remotePanels: true });
      yield* attachGoat2Terminal(wire, { threadId, terminalId: "client-t", cwd: "/repo", cols: 80, rows: 24 }).pipe(Stream.take(2), Stream.runCollect);
      yield* writeGoat2Terminal(wire, { threadId, terminalId: "client-t", data: "ls" });
      yield* resizeGoat2Terminal(wire, { threadId, terminalId: "client-t", cols: 80, rows: 24 });
      yield* clearGoat2Terminal(wire, { threadId, terminalId: "client-t" });
      yield* restartGoat2Terminal(wire, { threadId, terminalId: "client-t", cwd: "/repo", cols: 80, rows: 24 });
      yield* closeGoat2Terminal(wire, { threadId, terminalId: "client-t" });
    }), host));
    for (const type of ["terminal_list", "terminal_open", "subscribe_terminal", "terminal_input", "terminal_resize", "terminal_clear", "terminal_restart", "terminal_close"]) {
      expect(host.sent.find((frame) => frame.type === type)).toMatchObject({ threadId: "thread", machine: { nodeId: "node", name: "node" } });
    }
  });

  it("opens, writes, resizes, clears, restarts, and closes using host-assigned terminalIds", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "terminal_open") {
          return {
            type: "command_result",
            ok: true,
            value: {
              terminal: {
                terminalId: "host-t1",
                threadId: frame.threadId,
                cwd: frame.cwd ?? "/repo",
                argv: ["/bin/zsh"],
                title: "zsh",
                cols: frame.cols,
                rows: frame.rows,
                live: true,
              },
            },
          };
        }
        if (frame.type === "terminal_restart") {
          return {
            type: "command_result",
            ok: true,
            value: {
              terminal: {
                terminalId: "host-t2",
                threadId: "thread-1",
                cwd: "/repo",
                argv: ["/bin/zsh"],
                title: "zsh",
                cols: frame.cols,
                rows: frame.rows,
                live: true,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });
    const { opened, restarted, sent } = await run(
      scoped(
        (h, wire) =>
          Effect.gen(function* () {
            const opened = yield* openGoat2Terminal(wire, {
              threadId: "thread-1",
              terminalId: "term-1",
              cwd: "/repo",
              cols: 100,
              rows: 30,
            });
            yield* writeGoat2Terminal(wire, { threadId: "thread-1", terminalId: "term-1", data: "ls\n" });
            yield* resizeGoat2Terminal(wire, { threadId: "thread-1", terminalId: "term-1", cols: 120, rows: 40 });
            yield* clearGoat2Terminal(wire, { threadId: "thread-1", terminalId: "term-1" });
            const restarted = yield* restartGoat2Terminal(wire, {
              threadId: "thread-1",
              terminalId: "term-1",
              cwd: "/repo",
              cols: 90,
              rows: 25,
            });
            yield* closeGoat2Terminal(wire, { threadId: "thread-1", terminalId: "term-1" });
            return { opened, restarted, sent: h.sent };
          }),
        host,
      ),
    );
    expect(opened).toMatchObject({ threadId: "thread-1", terminalId: "term-1", status: "running", cols: 100, rows: 30 });
    expect(restarted).toMatchObject({ threadId: "thread-1", terminalId: "term-1", status: "running", cols: 90, rows: 25 });
    expect(sent).toEqual([
      expect.objectContaining({ type: "terminal_open", threadId: "thread-1", cwd: "/repo", cols: 100, rows: 30 }),
      { type: "terminal_input", terminalId: "host-t1", data: "ls\n" },
      { type: "terminal_resize", terminalId: "host-t1", cols: 120, rows: 40 },
      expect.objectContaining({ type: "terminal_clear", terminalId: "host-t1" }),
      expect.objectContaining({ type: "terminal_restart", terminalId: "host-t1", cols: 90, rows: 25 }),
      expect.objectContaining({ type: "terminal_close", terminalId: "host-t2" }),
    ]);
  });

  it("attaches and streams snapshot, replay, and exited events", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "terminal_list") {
          return { type: "command_result", ok: true, value: { terminals: [] } };
        }
        if (frame.type === "terminal_open") {
          return {
            type: "command_result",
            ok: true,
            value: {
              terminal: {
                terminalId: "host-t9",
                threadId: frame.threadId,
                cwd: frame.cwd ?? "/repo",
                argv: ["/bin/sh"],
                title: "sh",
                cols: frame.cols,
                rows: frame.rows,
                live: true,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
      subscriptions: {
        subscribe_terminal: [
          { type: "terminal_output", terminalId: "host-t9", cursor: { epoch: 1, position: 6 }, data: "hello\n", reset: true },
          { type: "terminal_exited", terminalId: "host-t9", reason: "exited", exitCode: 0 },
        ],
      },
    });
    const events = await run(
      scoped(
        (_h, wire) =>
          attachGoat2Terminal(wire, {
            threadId: "thread-1",
            terminalId: "term-1",
            cwd: "/repo",
            cols: 80,
            rows: 24,
          }).pipe(Stream.take(3), Stream.runCollect),
        host,
      ),
    );
    expect(events[0]).toMatchObject({ type: "snapshot", snapshot: { terminalId: "term-1", status: "running" } });
    // A reset frame replays the terminal from the start: a new attachment, never an append.
    expect(events[1]).toMatchObject({
      type: "snapshot",
      snapshot: { threadId: "thread-1", terminalId: "term-1", status: "running", history: "hello\n" },
    });
    expect(events[2]).toEqual({ type: "exited", threadId: "thread-1", terminalId: "term-1", exitCode: 0, exitSignal: null });
  });

  it("makes native renderers reset on a host reset or gap instead of appending the replay", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "terminal_list") {
          return { type: "command_result", ok: true, value: { terminals: [] } };
        }
        if (frame.type === "terminal_open") {
          return {
            type: "command_result",
            ok: true,
            value: {
              terminal: { terminalId: "host-t1", threadId: frame.threadId, cwd: "/repo", argv: ["/bin/sh"], title: "sh", cols: 80, rows: 24, live: true },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
      subscriptions: {
        subscribe_terminal: [
          { type: "terminal_output", terminalId: "host-t1", cursor: { epoch: 1, position: 14 }, data: "\u001b[?1049hvim", reset: true },
          { type: "terminal_output", terminalId: "host-t1", cursor: { epoch: 1, position: 18 }, data: " ok\n", reset: false },
          // Another viewer shrank the shared grid; the replay below must keep it.
          { type: "terminal_resized", terminalId: "host-t1", cols: 60, rows: 20 },
          // The core reconnected: the host replays from the start of the new attach.
          { type: "terminal_output", terminalId: "host-t1", cursor: { epoch: 2, position: 6 }, data: "$ ls\r\n", reset: true },
          // This reader fell behind the retained history: its next bytes follow a hole.
          { type: "terminal_output", terminalId: "host-t1", cursor: { epoch: 2, position: 90 }, data: "tail", reset: false, gap: true },
          { type: "terminal_output", terminalId: "host-t1", cursor: { epoch: 2, position: 94 }, data: "!", reset: false },
        ],
      },
    });
    const events = await run(
      scoped(
        (_h, wire) =>
          attachGoat2Terminal(wire, { threadId: "thread-1", terminalId: "term-1", cols: 80, rows: 24 }).pipe(
            Stream.take(7),
            Stream.runCollect,
          ),
        host,
      ),
    );
    // What the mobile output writer hands the native view: writeOutput(data, reset).
    let state = EMPTY_TERMINAL_BUFFER_STATE;
    let cursor = INITIAL_TERMINAL_OUTPUT_CURSOR;
    const writes: Array<[string, string]> = [];
    for (const event of events) {
      state = applyTerminalAttachStreamEvent(state, event);
      const update = readTerminalOutputUpdate(state.output, cursor);
      if (update.type === "none") continue;
      cursor = update.cursor;
      if (update.data.length > 0 || update.type === "reset") writes.push([update.type, update.data]);
    }
    expect(writes).toEqual([
      ["reset", ""],
      ["reset", "\u001b[?1049hvim"],
      ["append", " ok\n"],
      ["reset", "$ ls\r\n"],
      ["reset", "tail"],
      ["append", "!"],
    ]);
    expect(state.status).toBe("running");
    expect(state.grid).toMatchObject({ cols: 60, rows: 20 });
  });

  async function rendererWrites(live: boolean, frames: ReadonlyArray<Record<string, unknown>>, take: number) {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "terminal_list") {
          return {
            type: "command_result",
            ok: true,
            value: {
              terminals: [{ terminalId: "host-t1", threadId: "thread-1", cwd: "/repo", argv: ["/bin/sh"], title: "sh", cols: 80, rows: 24, live }],
            },
          };
        }
        return { type: "command_result", ok: true };
      },
      subscriptions: { subscribe_terminal: frames as never },
    });
    const events = await run(
      scoped(
        (_h, wire) =>
          attachGoat2Terminal(wire, { threadId: "thread-1", terminalId: "host-t1", cols: 80, rows: 24 }).pipe(
            Stream.take(take),
            Stream.runCollect,
          ),
        host,
      ),
    );
    let state = EMPTY_TERMINAL_BUFFER_STATE;
    let cursor = INITIAL_TERMINAL_OUTPUT_CURSOR;
    const writes: Array<[string, string]> = [];
    for (const event of events) {
      state = applyTerminalAttachStreamEvent(state, event);
      const update = readTerminalOutputUpdate(state.output, cursor);
      if (update.type === "none") continue;
      cursor = update.cursor;
      if (update.data.length > 0) writes.push([update.type, update.data]);
    }
    return { writes, state, events };
  }

  it("keeps a clear (an empty reset) an in-place erase that starts no new attachment", async () => {
    const { writes, state } = await rendererWrites(true, [
      { type: "terminal_output", terminalId: "host-t1", cursor: { epoch: 1, position: 3 }, data: "$ x", reset: true },
      { type: "terminal_output", terminalId: "host-t1", cursor: { epoch: 1, position: 3 }, data: "", reset: true },
    ], 3);
    // The erase keeps the modes the running program negotiated, and no new generation resizes it.
    expect(writes).toEqual([["reset", "$ x"], ["append", "\u001b[H\u001b[2J\u001b[3J"]]);
    expect(state.lifecycleVersion).toBe(1);
  });

  it("replays an ended terminal's trimmed history without reporting it running", async () => {
    const { writes, state, events } = await rendererWrites(false, [
      { type: "terminal_output", terminalId: "host-t1", cursor: { epoch: 1, position: 4000 }, data: "last lines", reset: false, gap: true },
      { type: "terminal_exited", terminalId: "host-t1", reason: "exited", exitCode: 0 },
    ], 3);
    expect(writes).toEqual([["reset", "last lines"]]);
    // A snapshot that says running would make the session driver treat the exit after it as a shell that just ended.
    expect(events.filter((event) => event.type === "snapshot").map((event) => event.snapshot.status)).toEqual(["exited", "exited"]);
    expect(state.status).toBe("exited");
  });

  it("maps cwd_not_found and missing observed terminal to typed TerminalError", async () => {
    const methods = registerGoat2TerminalMethods();
    expect(Object.keys(methods)).toEqual(
      expect.arrayContaining([
        WS_METHODS.terminalOpen,
        WS_METHODS.terminalAttach,
        WS_METHODS.terminalObserve,
        WS_METHODS.terminalWrite,
        WS_METHODS.terminalResize,
        WS_METHODS.terminalClear,
        WS_METHODS.terminalRestart,
        WS_METHODS.terminalClose,
      ]),
    );
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "terminal_open") {
          return {
            type: "command_result",
            ok: false,
            error: { code: "not_found", reason: "cwd_not_found", message: "Missing cwd", retryable: false },
          };
        }
        return { type: "command_result", ok: true, value: { terminals: [] } };
      },
    });
    const [openErr, obsErr] = await run(
      scoped(
        (_h, wire) =>
          Effect.all([
            Effect.flip(openGoat2Terminal(wire, { threadId: "t-1", terminalId: "term-1", cwd: "/missing" })),
            Effect.flip(Stream.runCollect(observeGoat2Terminal(wire, { threadId: "t-1", terminalId: "missing" }))),
          ]),
        host,
      ),
    );
    expect(openErr).toBeInstanceOf(TerminalCwdNotFoundError);
    expect(obsErr).toBeInstanceOf(TerminalSessionLookupError);
  });

  it("preserves distinct tab-to-host terminal mappings across wire reconnects and avoids stealing claimed shells", async () => {
    const envHello = {
      type: "phone_hello",
      hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
      environmentId: "machine-reconnect-tabs",
      label: "Machine",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
    };
    let nextHostId = 1;
    const hostTerminals = new Map<
      string,
      {
        terminalId: string;
        threadId: string;
        cwd: string;
        argv: string[];
        title: string;
        cols: number;
        rows: number;
        live: boolean;
      }
    >();
    const makeReconnectingHost = () =>
      makeHostDouble({
        hello: envHello,
        command: (frame) => {
          if (frame.type === "terminal_list") {
            return {
              type: "command_result",
              ok: true,
              value: {
                terminals: [...hostTerminals.values()].filter((t) => t.threadId === frame.threadId),
              },
            };
          }
          if (frame.type === "terminal_open") {
            const terminalId = `host-shell-${nextHostId++}`;
            const summary = {
              terminalId,
              threadId: frame.threadId,
              cwd: frame.cwd ?? "/repo",
              argv: ["/bin/zsh"],
              title: "zsh",
              cols: frame.cols,
              rows: frame.rows,
              live: true,
            };
            hostTerminals.set(terminalId, summary);
            return { type: "command_result", ok: true, value: { terminal: summary } };
          }
          if (frame.type === "terminal_close") {
            hostTerminals.delete(frame.terminalId);
            return { type: "command_result", ok: true };
          }
          return { type: "command_result", ok: true };
        },
        subscriptions: {
          subscribe_terminal: (frame) => [
            {
              type: "terminal_output",
              terminalId: frame.terminalId,
              cursor: { epoch: 1, position: 1 },
              data: `from:${frame.terminalId}`,
              reset: false,
            },
          ],
        },
      });

    // Connection 1: open two distinct tabs on the same thread.
    const host1 = makeReconnectingHost();
    await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            yield* openGoat2Terminal(wire, { threadId: "t-multi", terminalId: "term-1", cwd: "/repo" });
            yield* openGoat2Terminal(wire, { threadId: "t-multi", terminalId: "term-2", cwd: "/repo" });
          }),
        host1,
      ),
    );
    expect([...hostTerminals.keys()]).toEqual(["host-shell-1", "host-shell-2"]);

    // Connection 2 (simulated reconnect with a fresh Wire): both tabs reattach to their own host shells
    // and an unmapped third tab with resume: true opens a new shell instead of stealing host-shell-1/2.
    const host2 = makeReconnectingHost();
    const { tab1Events, tab2Events, tab3Events, sent } = await run(
      scoped(
        (h, wire) =>
          Effect.gen(function* () {
            const tab1Events = yield* attachGoat2Terminal(wire, {
              threadId: "t-multi",
              terminalId: "term-1",
              cwd: "/repo",
              resume: true,
            }).pipe(Stream.take(2), Stream.runCollect);
            const tab2Events = yield* attachGoat2Terminal(wire, {
              threadId: "t-multi",
              terminalId: "term-2",
              cwd: "/repo",
              resume: true,
            }).pipe(Stream.take(2), Stream.runCollect);
            const tab3Events = yield* attachGoat2Terminal(wire, {
              threadId: "t-multi",
              terminalId: "term-3",
              cwd: "/repo",
              resume: true,
            }).pipe(Stream.take(2), Stream.runCollect);
            yield* writeGoat2Terminal(wire, { threadId: "t-multi", terminalId: "term-2", data: "pwd\n" });
            yield* closeGoat2Terminal(wire, { threadId: "t-multi" });
            return { tab1Events, tab2Events, tab3Events, sent: h.sent };
          }),
        host2,
      ),
    );

    expect(tab1Events[1]).toMatchObject({ type: "output", terminalId: "term-1", data: "from:host-shell-1" });
    expect(tab2Events[1]).toMatchObject({ type: "output", terminalId: "term-2", data: "from:host-shell-2" });
    expect(tab3Events[1]).toMatchObject({ type: "output", terminalId: "term-3", data: "from:host-shell-3" });
    expect(sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "subscribe_terminal", terminalId: "host-shell-1" }),
        expect.objectContaining({ type: "subscribe_terminal", terminalId: "host-shell-2" }),
        expect.objectContaining({ type: "subscribe_terminal", terminalId: "host-shell-3" }),
        { type: "terminal_input", terminalId: "host-shell-2", data: "pwd\n" },
      ]),
    );
  });
});

describe("GOAT 2 terminal grid (075 P1-5)", () => {
  it("asks for resize notifications, maps terminal_resized to activity, and skips unknown frames", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "terminal_list") return { type: "command_result", ok: true, value: { terminals: [] } };
        if (frame.type === "terminal_open") {
          return {
            type: "command_result",
            ok: true,
            value: { terminal: { terminalId: "host-t5", threadId: frame.threadId, cwd: "/repo", argv: ["/bin/sh"], title: "sh", cols: frame.cols, rows: frame.rows, live: true } },
          };
        }
        return { type: "command_result", ok: true };
      },
      subscriptions: {
        subscribe_terminal: [
          { type: "terminal_output", terminalId: "host-t5", cursor: { epoch: 1, position: 2 }, data: "$ " },
          // A frame an older client does not know: counted, never dispatched, the stream goes on.
          { type: "terminal_future_thing", terminalId: "host-t5" } as never,
          { type: "terminal_resized", terminalId: "host-t5", cols: 132, rows: 50 },
          { type: "terminal_exited", terminalId: "host-t5", reason: "exited", exitCode: 0 },
        ],
      },
    });
    const events = await run(
      scoped(
        (_h, wire) =>
          attachGoat2Terminal(wire, { threadId: "thread-5", terminalId: "term-5", cwd: "/repo", cols: 80, rows: 24 }).pipe(
            Stream.take(4),
            Stream.runCollect,
          ),
        host,
      ),
    );
    expect(host.sent.find((frame) => frame.type === "subscribe_terminal")).toMatchObject({ resizeNotifications: true });
    expect([...events].map((event) => event.type)).toEqual(["snapshot", "output", "activity", "exited"]);
    expect(events[2]).toEqual({
      type: "activity", threadId: "thread-5", terminalId: "term-5", hasRunningSubprocess: true, label: "", cols: 132, rows: 50,
    });
  });

  it("sends after cursor {epoch, position} on resume and forwards T3 programState and leads", async () => {
    const summary = {
      terminalId: "host-t6",
      threadId: "thread-6",
      cwd: "/repo",
      argv: ["/bin/sh"],
      title: "sh",
      cols: 80,
      rows: 24,
      live: true,
    };
    let subscribeCalls = 0;
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "terminal_list") {
          return { type: "command_result", ok: true, value: { terminals: [summary] } };
        }
        if (frame.type === "terminal_open") {
          return { type: "command_result", ok: true, value: { terminal: summary } };
        }
        return { type: "command_result", ok: true };
      },
      subscriptions: {
        subscribe_terminal: () => {
          subscribeCalls += 1;
          if (subscribeCalls === 1) {
            return [
              { type: "terminal_output", terminalId: "host-t6", cursor: { epoch: 7, position: 42 }, data: "hi" },
              {
                type: "terminal_status",
                terminalId: "host-t6",
                status: "running",
                programState: { state: "blocked", blockedKind: "permission", title: "Approve" },
              } as never,
              { type: "terminal_resized", terminalId: "host-t6", cols: 120, rows: 40, leads: false } as never,
            ];
          }
          return [
            { type: "terminal_output", terminalId: "host-t6", cursor: { epoch: 7, position: 48 }, data: " again" },
          ];
        },
      },
    });
    const firstEvents = await run(
      scoped(
        (_h, wire) =>
          attachGoat2Terminal(wire, { threadId: "thread-6", terminalId: "term-6", cwd: "/repo", cols: 80, rows: 24 }).pipe(
            Stream.take(4),
            Stream.runCollect,
          ),
        host,
      ),
    );
    let state = EMPTY_TERMINAL_BUFFER_STATE;
    for (const event of firstEvents) {
      state = applyTerminalAttachStreamEvent(state, event);
    }
    expect(state.byteCursor).toBe(42);
    expect(state.programState).toEqual({ state: "blocked", blockedKind: "permission", title: "Approve" });
    expect(state.leads).toBe(false);
    expect(state.hostTerminalId).toBe("host-t6");

    // Re-attach on a fresh wire reconnect with resume: true sends the exact saved { epoch: 7, position: 42 } cursor!
    const host2 = makeHostDouble({
      command: (frame) => {
        if (frame.type === "terminal_list") {
          return { type: "command_result", ok: true, value: { terminals: [summary] } };
        }
        return { type: "command_result", ok: true };
      },
      subscriptions: {
        subscribe_terminal: [
          { type: "terminal_resume", terminalId: "host-t6", cursor: { epoch: 7, position: 42 }, resumed: true },
          { type: "terminal_output", terminalId: "host-t6", cursor: { epoch: 7, position: 48 }, data: " again" },
        ],
      },
    });
    const resumedEvents = await run(
      scoped(
        (_h, wire) =>
          attachGoat2Terminal(wire, {
            threadId: "thread-6",
            terminalId: "term-6",
            cwd: "/repo",
            cols: 80,
            rows: 24,
            resume: true,
          }).pipe(Stream.take(3), Stream.runCollect),
        host2,
      ),
    );
    const subscribeFrame = host2.sent.find((frame) => frame.type === "subscribe_terminal");
    expect(subscribeFrame).toMatchObject({
      terminalId: "host-t6",
      after: { epoch: 7, position: 42 },
    });
    const prevConfirmed = state.resumeConfirmedVersion;
    for (const event of resumedEvents) {
      state = applyTerminalAttachStreamEvent(state, event);
    }
    // Matching resume must preserve prior output ('hi' + ' again' === 'hi again') and confirm continuity.
    expect(readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR)).toMatchObject({
      data: "hi again",
    });
    expect(state.byteCursor).toBe(48);
    expect(state.cursorEpoch).toBe(7);
    expect(state.restartVersion).toBe(0);
    expect(state.resumeConfirmedVersion).toBeGreaterThan(prevConfirmed);
  });
});
