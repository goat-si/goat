import { ThreadId } from "@goat2/contracts";
import { expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import {
  INITIAL_TERMINAL_OUTPUT_CURSOR,
  readTerminalOutputBytesUpdate,
  terminalOutputReplay,
} from "../../../../packages/client-runtime/src/state/terminalSession";
import { terminalRuntime } from "../terminal/terminalRuntime";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { installTerminalHost, setTerminalVisible, terminalEnvironment } from "./terminal";

function withTerminal(run: (view: {
  emit: (frame: HostFrame) => void;
  replay: () => string;
  status: () => string;
  error: () => string | null;
  grid: () => { readonly cols: number; readonly rows: number } | null;
  generation: () => number;
  subId: string;
  terminalId: string;
  sent: ClientFrame[];
  threadId: ThreadId;
}) => void) {
  const sent: ClientFrame[] = [];
  const receivers = new Set<(frame: HostFrame) => void>();
  const transport: Transport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame(receive) {
      receivers.add(receive);
      return () => { receivers.delete(receive); };
    },
    onState: () => () => {},
    close: () => {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const threadId = ThreadId.make("t-test");
  const terminalId = "t1";
  const removeHost = installTerminalHost(client);
  setTerminalVisible(threadId, true);
  const atom = terminalEnvironment.attach({ environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId, terminalId } });
  const unmount = appAtomRegistry.mount(atom);
  try {
    const subscribe = sent.find((frame) => frame.type === "subscribe_terminal");
    expect(subscribe?.terminalId).toBe(terminalId);
    const buffer = () => {
      const result = appAtomRegistry.get(atom);
      if (result._tag !== "Success") throw new Error("Expected an attached terminal");
      return result.value;
    };
    run({
      emit: (frame) => { for (const receive of receivers) receive(frame); },
      replay: () => terminalOutputReplay(buffer().output),
      status: () => buffer().status,
      error: () => buffer().error,
      grid: () => buffer().grid,
      generation: () => buffer().output.generation,
      subId: subscribe!.subId, terminalId, sent, threadId,
    });
  } finally {
    unmount();
    setTerminalVisible(threadId, false);
    removeHost();
  }
}

it("buffers hidden output and clears the renderer history on either a gap or a reset", () => {
  withTerminal(({ emit, replay, subId, terminalId, threadId }) => {
    const output = (epoch: number, position: number, data: string, flags: { gap?: boolean; reset?: boolean } = {}) =>
      emit({ type: "terminal_output", subId, terminalId, cursor: { epoch, position }, data, ...flags });
    output(12, 6, "before");
    expect(replay()).toBe("before");
    setTerminalVisible(threadId, false);
    output(12, 57, "after gap", { gap: true });
    output(12, 65, " and more");
    expect(replay()).toBe("before");
    setTerminalVisible(threadId, true);
    expect(replay()).toBe("after gap and more");
    output(13, 3, "new", { reset: true });
    expect(replay()).toBe("new");
  });
});

it("applies a host clear in place: modes, status and generation stay, as v1's cleared event", () => {
  withTerminal(({ emit, replay, status, generation, subId, terminalId, sent }) => {
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 12 }, data: "\u001b[?2004hprompt$ " });
    emit({ type: "terminal_exited", subId, terminalId, reason: "killed" });
    expect(status()).toBe("exited");
    const before = generation();
    // terminal_clear: an empty reset under a new epoch on the same subscription (ws.rs a_clear_resets_every_open_view).
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 2, position: 0 }, data: "", reset: true });
    expect(status()).toBe("exited");
    expect(generation()).toBe(before);
    // A fresh emulator still replays the bracketed-paste mode the program set before the erase.
    expect(replay().startsWith("\u001b[?2004h")).toBe(true);
    expect(replay()).not.toBe("\u001b[?2004hprompt$ ");
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 2, position: 5 }, data: "after" });
    expect(replay().endsWith("after")).toBe(true);
    expect(sent.filter((frame) => frame.type === "subscribe_terminal")).toHaveLength(1);
  });
});

it("still treats an empty reset after a lost core connection as a new attach", () => {
  withTerminal(({ emit, replay, status, generation, subId, terminalId }) => {
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 3 }, data: "old" });
    emit({ type: "terminal_exited", subId, terminalId, reason: "core_disconnected" });
    expect(status()).toBe("starting");
    const before = generation();
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 2, position: 0 }, data: "", reset: true });
    expect(replay()).toBe("");
    expect(status()).toBe("running");
    expect(generation()).not.toBe(before);
  });
});

it.each(["signaled", "core_disconnected"] as const)("keeps the view on the same subscription through %s and reset", (reason) => {
  withTerminal(({ emit, replay, status, subId, terminalId, sent }) => {
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 3 }, data: "old" });
    emit({ type: "terminal_exited", subId, terminalId, reason });
    expect(status()).toBe("starting");
    expect(replay()).toBe("old");
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 2, position: 3 }, data: "new", reset: true });
    expect(status()).toBe("running");
    expect(replay()).toBe("new");
    emit({ type: "terminal_exited", subId, terminalId, reason: "killed" });
    expect(status()).toBe("exited");
    expect(sent.filter((frame) => frame.type === "subscribe_terminal")).toHaveLength(1);
  });
});

it("treats the final reason after a signaled shell as final even if the reason repeats", () => {
  withTerminal(({ emit, status, subId, terminalId, sent }) => {
    const loss = { type: "terminal_exited" as const, subId, terminalId, reason: "signaled" };
    emit(loss);
    expect(status()).toBe("starting");
    emit(loss);
    expect(status()).toBe("exited");
    expect(sent.filter((frame) => frame.type === "subscribe_terminal")).toHaveLength(1);
  });
});

it("keeps the last output and displays the host error if core recovery fails", () => {
  withTerminal(({ emit, replay, status, error, subId, terminalId, sent }) => {
    const message = `${terminalId}: could not attach again to the terminal`;
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 4 }, data: "last" });
    emit({ type: "terminal_exited", subId, terminalId, reason: "core_disconnected" });
    emit({ type: "error", subId, code: "terminal_error", message });
    expect(status()).toBe("error");
    expect(error()).toBe(message);
    expect(replay()).toBe("last");
    expect(sent.filter((frame) => frame.type === "subscribe_terminal")).toHaveLength(1);
  });
});

it("a refused write or resize is shown but leaves a live terminal live so typing still works", () => {
  withTerminal(({ emit, status, error, subId, terminalId, sent, replay }) => {
    const refusal = { type: "error", code: "terminal_error", message: `${terminalId}: terminal core rpc failed: busy` } as const;
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 2 }, data: "$ " });
    expect(status()).toBe("running");
    emit(refusal);
    expect(status()).toBe("running");
    expect(error()).toBe(refusal.message);
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 3 }, data: "x" });
    expect(replay()).toBe("$ x");
    expect(error()).toBeNull();
    emit(refusal);
    expect(status()).toBe("running");
    expect(error()).toBe(refusal.message);
    expect(sent.filter((frame) => frame.type === "subscribe_terminal")).toHaveLength(1);

    emit({ type: "error", subId, code: "terminal_error", message: `${terminalId}: could not attach again` });
    expect(status()).toBe("error");
  });
});

// 075 P1-5: another viewer's resize arrives as terminal_resized; the view takes it as the shared grid
// (the surface draws at most that grid) and sends no resize back.
it("asks for resize notifications and takes the shared grid from terminal_resized", () => {
  withTerminal(({ emit, grid, status, replay, subId, terminalId, sent }) => {
    expect(sent.find((frame) => frame.type === "subscribe_terminal")).toMatchObject({ resizeNotifications: true });
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 2 }, data: "$ " });
    emit({ type: "terminal_resized", subId, terminalId, cols: 100, rows: 40 });
    expect(grid()).toEqual({ cols: 100, rows: 40 });
    emit({ type: "terminal_resized", subId: "another-view", terminalId, cols: 20, rows: 5 });
    expect(grid()).toEqual({ cols: 100, rows: 40 });
    expect(status()).toBe("running");
    expect(replay()).toBe("$ ");
    expect(sent.filter((frame) => frame.type === "terminal_resize")).toHaveLength(0);
  });
});

// An older client meets frames it does not know: a future terminal frame on its subscription changes nothing.
it("ignores an unknown frame on a terminal subscription", () => {
  withTerminal(({ emit, status, replay, subId, terminalId, sent }) => {
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 2 }, data: "$ " });
    emit({ type: "terminal_future_thing", subId, terminalId, cols: 1 } as unknown as HostFrame);
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 3 }, data: "x" });
    expect(status()).toBe("running");
    expect(replay()).toBe("$ x");
    expect(sent.filter((frame) => frame.type === "subscribe_terminal")).toHaveLength(1);
  });
});

it("keeps a remote_unreachable subscription error recoverable (starting) instead of terminal error", () => {
  withTerminal(({ emit, status, error, replay, subId, terminalId }) => {
    emit({ type: "terminal_output", subId, terminalId, cursor: { epoch: 1, position: 2 }, data: "$ " });
    expect(status()).toBe("running");
    emit({ type: "error", subId, code: "remote_unreachable", message: "Studio is offline" });
    expect(status()).toBe("starting");
    expect(error()).toBe("Studio is offline");
    expect(replay()).toBe("$ ");
  });
});

it("streams raw Uint8Array terminal_output across split Korean and emoji UTF-8 boundaries and distinguishes binary reset from clear", () => {
  const sent: ClientFrame[] = [];
  const receivers = new Set<(frame: HostFrame) => void>();
  const transport: Transport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame(receive) {
      receivers.add(receive);
      return () => { receivers.delete(receive); };
    },
    onState: () => () => {},
    close: () => {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const threadId = ThreadId.make("t-binary-utf8");
  const terminalId = "t-bin";
  const removeHost = installTerminalHost(client);
  setTerminalVisible(threadId, true);
  const atom = terminalEnvironment.attach({ environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId, terminalId } });
  const unmount = appAtomRegistry.mount(atom);
  try {
    const subscribe = sent.find((frame) => frame.type === "subscribe_terminal");
    expect(subscribe?.terminalId).toBe(terminalId);
    const subId = subscribe!.subId;
    const emit = (frame: unknown) => {
      for (const receive of receivers) receive(frame as HostFrame);
    };
    const buffer = () => {
      const result = appAtomRegistry.get(atom);
      if (result._tag !== "Success") throw new Error("Expected an attached terminal");
      return result.value;
    };

    const full = new TextEncoder().encode("안녕하세요 🚀 완료");
    const c1 = full.subarray(0, 2); // splits '안'
    const c2 = full.subarray(2, 18); // spans into '🚀'
    const c3 = full.subarray(18); // finishes '🚀 완료'

    // Initial binary reset frame (data is empty string; bytes carries payload) must NOT be misclassified as clear.
    emit({
      type: "terminal_output",
      subId,
      terminalId,
      cursor: { epoch: 1, position: c1.byteLength },
      data: "",
      bytes: c1,
      reset: true,
    });
    let cursor = readTerminalOutputBytesUpdate(buffer().output, INITIAL_TERMINAL_OUTPUT_CURSOR);
    expect(cursor.type).toBe("reset");
    expect(cursor.type === "reset" ? Array.from(cursor.bytes) : []).toEqual(Array.from(c1));

    emit({
      type: "terminal_output",
      subId,
      terminalId,
      cursor: { epoch: 1, position: c1.byteLength + c2.byteLength },
      data: "",
      bytes: c2,
    });
    const u2 = readTerminalOutputBytesUpdate(buffer().output, cursor.cursor);
    expect(u2.type).toBe("append");
    expect(u2.type === "append" ? Array.from(u2.bytes) : []).toEqual(Array.from(c2));

    emit({
      type: "terminal_output",
      subId,
      terminalId,
      cursor: { epoch: 1, position: full.byteLength },
      data: "",
      bytes: c3,
    });
    const u3 = readTerminalOutputBytesUpdate(buffer().output, u2.cursor);
    expect(u3.type).toBe("append");
    expect(u3.type === "append" ? Array.from(u3.bytes) : []).toEqual(Array.from(c3));

    // Reassembled replay and terminalRuntime tail both have zero replacement characters.
    expect(terminalOutputReplay(buffer().output)).toBe("안녕하세요 🚀 완료");
    expect(terminalRuntime.tail(threadId, terminalId)).toContain("안녕하세요 🚀 완료");
    expect(terminalRuntime.tail(threadId, terminalId)).not.toContain("\uFFFD");

    // Non-empty binary reset starts a fresh generation with its payload (never a clear).
    const beforeGen = buffer().output.generation;
    const nextResetBytes = new TextEncoder().encode("재시작 🎉");
    emit({
      type: "terminal_output",
      subId,
      terminalId,
      cursor: { epoch: 2, position: nextResetBytes.byteLength },
      data: "",
      bytes: nextResetBytes,
      reset: true,
    });
    expect(buffer().output.generation).not.toBe(beforeGen);
    expect(terminalOutputReplay(buffer().output)).toBe("재시작 🎉");

    // Empty binary reset (bytes.byteLength === 0) IS treated as an in-place clear.
    const clearedGen = buffer().output.generation;
    emit({
      type: "terminal_output",
      subId,
      terminalId,
      cursor: { epoch: 3, position: 0 },
      data: "",
      bytes: new Uint8Array(0),
      reset: true,
    });
    expect(buffer().output.generation).toBe(clearedGen);
    expect(terminalOutputReplay(buffer().output)).toContain("\u001b[H\u001b[2J\u001b[3J");
  } finally {
    unmount();
    setTerminalVisible(threadId, false);
    removeHost();
  }
});
