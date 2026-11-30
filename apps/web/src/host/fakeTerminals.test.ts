import { expect, it } from "vitest";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { FakeTerminals } from "./fakeTerminals.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, FrameOf, HostFrame, TerminalCursor, TerminalFrame } from "./wire.ts";

const grid = { cols: 80, rows: 24 };
const open = { type: "terminal_open" as const, threadId: "t-copy", ...grid };

function setup() {
  const jobs: Array<() => void> = [];
  const frames: TerminalFrame[] = [];
  const fake = new FakeTerminals({ schedule: (job) => jobs.push(job), deliver: (frame) => frames.push(frame) });
  const { terminalId } = fake.open({ ...open, reqId: "open", clientRequestId: "open" }, "/work");
  const subscribe = (subId: string, after?: TerminalCursor, size = grid) =>
    fake.subscribe({ type: "subscribe_terminal", subId, terminalId, ...(after ? { after } : {}), ...size });
  const write = (data: string) => fake.input({ type: "terminal_input", terminalId, data });
  const drain = () => { while (jobs.length > 0) jobs.shift()!(); };
  const output = () => frames.filter((frame) => frame.type === "terminal_output");
  return { fake, frames, jobs, terminalId, subscribe, write, drain, output };
}

it.each(["signaled", "core_disconnected"] as const)("drains each attach in order and follows %s on the same view", (reason) => {
  const { fake, frames, jobs, terminalId, subscribe, write, drain, output } = setup();
  subscribe("old-view");
  write("old-attach-é");
  // Stage old attach output without letting the connection consume its queued frames first.
  const writeJob = jobs.pop()!;
  writeJob();
  fake.end(terminalId, reason);
  fake.recover(terminalId, { type: "restart", data: "new shell" });
  subscribe("new-view");
  drain();

  const first = output()[0]!;
  const restart = output().find((frame) => frame.subId === "old-view" && frame.reset)!;
  expect(restart.cursor.epoch).not.toBe(first.cursor.epoch);
  expect(frames.filter((frame) => frame.subId === "old-view")).toEqual([
    first,
    { ...first, data: "old-attach-é", cursor: { epoch: first.cursor.epoch, position: first.cursor.position + 13 } },
    { type: "terminal_exited", terminalId, subId: "old-view", reason },
    { ...restart, cursor: { epoch: restart.cursor.epoch, position: 9 }, data: "new shell", reset: true },
  ]);
  expect(frames.filter((frame) => frame.subId === "new-view")).toEqual([
    { type: "terminal_output", terminalId, subId: "new-view", cursor: restart.cursor, data: "new shell" },
  ]);
});

it("clear resets every view and any older cursor to empty under a new epoch", () => {
  const { fake, frames, terminalId, subscribe, write, drain, output } = setup();
  subscribe("view");
  write("ls\r");
  drain();
  const before = output().at(-1)!;
  expect(fake.clear(terminalId)).toBe(true);
  drain();
  const reset = output().at(-1)!;
  expect(reset).toEqual({ type: "terminal_output", terminalId, subId: "view", cursor: { epoch: reset.cursor.epoch, position: 0 }, data: "", reset: true });
  expect(reset.cursor.epoch).not.toBe(before.cursor.epoch);
  subscribe("stale", before.cursor);
  drain();
  expect(frames.at(-1)).toMatchObject({ subId: "stale", data: "", reset: true, cursor: reset.cursor });
  fake.end(terminalId, "exited");
  expect(fake.clear(terminalId)).toBe(true);
  expect(fake.clear("t404")).toBe(false);
});

it("reports the final reason after signaled and retains output for a later view", () => {
  const { fake, frames, terminalId, subscribe, drain } = setup();
  subscribe("view");
  fake.end(terminalId, "signaled");
  fake.recover(terminalId, { type: "final", reason: "stopped_by_restart" });
  subscribe("readback");
  drain();
  const exits = frames.filter((frame) => frame.type === "terminal_exited");
  expect(exits.filter((frame) => frame.subId === "view").map((frame) => frame.reason)).toEqual(["signaled", "stopped_by_restart"]);
  expect(exits.filter((frame) => frame.subId === "readback").map((frame) => frame.reason)).toEqual(["stopped_by_restart"]);
  expect(fake.list("t-copy")).toEqual([expect.objectContaining({ terminalId, live: false })]);
});

it("ends a failed core recovery with a scoped error after the last output", () => {
  const { fake, frames, terminalId, subscribe, drain, output } = setup();
  subscribe("view");
  fake.end(terminalId, "core_disconnected");
  fake.recover(terminalId, { type: "error", message: "could not attach again to the terminal" });
  drain();
  expect(frames).toEqual([
    output()[0],
    { type: "terminal_exited", subId: "view", terminalId, reason: "core_disconnected" },
    { type: "error", subId: "view", code: "terminal_error", message: terminalId + ": could not attach again to the terminal" },
  ]);
});

it("reports a gap when the shared frame queue falls behind a terminal's bounded history", () => {
  const { fake, frames, jobs, terminalId, subscribe, write, drain, output } = setup();
  subscribe("one");
  subscribe("two");
  drain();
  const { position } = output()[0]!.cursor;
  frames.length = 0;
  const chunk = "é".repeat(8192);
  for (let i = 0; i < 100; i++) write(chunk);
  jobs.shift()!(); // The queued input runs while the connection's output remains undrained.
  fake.end(terminalId, "exited");
  jobs.shift()!(); // One batch from the per-connection frame queue.
  expect(output()).toHaveLength(64);
  drain();
  const end = position + 100 * 16384;
  for (const subId of ["one", "two"]) {
    const view = output().filter((frame) => frame.subId === subId);
    const gap = view.findIndex((frame) => frame.gap);
    expect(gap).toBeGreaterThan(0);
    expect(view[gap]!.cursor.position - 16384).toBeGreaterThan(view[gap - 1]!.cursor.position);
    expect(view.every((frame) => frame.data === chunk)).toBe(true);
    expect(view.at(-1)?.cursor.position).toBe(end);
    expect(frames.findLast((frame) => frame.subId === subId)).toMatchObject({ type: "terminal_exited", reason: "exited" });
  }
});

it("refuses an invalid grid and drops input quietly until a valid view resubscribes", () => {
  const { frames, terminalId, subscribe, write, drain, output } = setup();
  subscribe("first");
  drain();
  for (let i = 0; i < 1024; i++) write("a");
  write("overflow");
  drain();
  const after = output().at(-1)!.cursor;
  expect(after.position - output()[0]!.cursor.position).toBe(1024);
  subscribe("zero-cols", after, { cols: 0, rows: 24 });
  subscribe("zero-rows", after, { cols: 80, rows: 0 });
  write("still stopped");
  drain();
  expect(frames.filter((frame) => frame.type === "error")).toMatchObject([
    { code: "terminal_error", message: terminalId + ": input dropped: the terminal core is not keeping up; type or paste it again" },
    { code: "terminal_error", subId: "zero-cols", message: terminalId + ": cols and rows must be at least 1" },
    { code: "terminal_error", subId: "zero-rows", message: terminalId + ": cols and rows must be at least 1" },
  ]);
  expect(output().at(-1)?.cursor).toEqual(after);
  subscribe("new", after);
  write("allowed");
  drain();
  expect(output().filter((frame) => frame.subId === "new").map((frame) => frame.data)).toEqual(["", "allowed"]);
});

// Review P3-T: the client resubscribes on the notice; while the core stays stalled that view must not end the episode,
// or every keystroke prints the notice again. The real client runs against the demo host with its core held.
it("shows one overflow notice for a sustained stall and takes input again once the core catches up", async () => {
  const jobs: Array<() => void> = [];
  const core: Array<() => void> = [];
  let target = jobs;
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const fake = new FakeTerminals({ schedule: (job) => target.push(job), deliver: (frame) => { for (const cb of frameCbs) cb(frame); } });
  const { terminalId } = fake.open({ ...open, reqId: "open", clientRequestId: "open" }, "/work");
  const sent: ClientFrame[] = [];
  const transport: Transport = {
    state: "connecting",
    send(frame) {
      sent.push(frame);
      if (frame.type === "subscribe_terminal") fake.subscribe(frame);
      else if (frame.type === "unsubscribe") fake.unsubscribe(frame.subId);
      else if (frame.type === "terminal_input") {
        // With no core job held the queue is empty, so the only job an input can add is the core's; otherwise it is
        // the overflow notice.
        target = core.length === 0 ? core : jobs;
        try { fake.input(frame); } finally { target = jobs; }
      }
    },
    onFrame(cb) { frameCbs.add(cb); return () => { frameCbs.delete(cb); }; },
    onState(cb) { stateCbs.add(cb); return () => { stateCbs.delete(cb); }; },
    close() {},
  };
  const drain = () => { while (jobs.length > 0) jobs.shift()!(); };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const seen: HostFrame[] = [];
  client.watchTerminal(terminalId, grid, (frame) => seen.push(frame));
  (transport as { state: ConnectionState }).state = "open";
  for (const cb of stateCbs) cb("open");
  drain();
  // The core stalls: 1,024 keystrokes fill the connection's queue and the rest overflow.
  for (let i = 0; i < 1100; i++) {
    await client.writeTerminal(terminalId, "a");
    drain();
  }
  expect(seen.filter((frame) => frame.type === "error")).toMatchObject([
    { code: "terminal_error", message: terminalId + ": input dropped: the terminal core is not keeping up; type or paste it again" },
  ]);
  expect(sent.filter((frame) => frame.type === "subscribe_terminal")).toHaveLength(2);
  // The core catches up: the resubscribed view types again.
  core.shift()!();
  drain();
  await client.writeTerminal(terminalId, "b");
  expect(core).toHaveLength(1);
  core.shift()!();
  drain();
  const output = seen.filter((frame) => frame.type === "terminal_output").map((frame) => frame.data).join("");
  expect(output.endsWith("a".repeat(1024) + "b")).toBe(true);
  expect(seen.filter((frame) => frame.type === "error")).toHaveLength(1);
  client.close();
});

it("resumes on byte boundaries and resets a cursor from another attach", () => {
  const { subscribe, write, drain, output } = setup();
  subscribe("first");
  drain();
  const { epoch, position } = output()[0]!.cursor;
  write("é終!");
  drain();
  subscribe("middle", { epoch, position: position + 1 });
  subscribe("stale", { epoch: epoch + 1, position });
  drain();
  expect(output().find((frame) => frame.subId === "middle")).toMatchObject({ data: "終!", gap: true, cursor: { epoch, position: position + 6 } });
  expect(output().find((frame) => frame.subId === "stale")).toMatchObject({ data: "GOAT demo terminal\r\n$ ", reset: true, cursor: { epoch, position } });
});

it("restart answers the same program under a new id, ends the old view with killed and dedupes a repeat", async () => {
  const fake = new FakeHost(demoWorld(), { connect: "never" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  fake.reconnect();
  const old = (await client.command(open, "open-1")).value!.terminal!;
  const ended = new Promise<string>((resolve) => {
    const stop = client.watchTerminal(old.terminalId, grid, (frame) => {
      if (frame.type === "terminal_exited") { stop(); resolve(frame.reason); }
    });
  });
  const restart = { type: "terminal_restart" as const, terminalId: old.terminalId, cols: 100, rows: 30 };
  const first = await client.command(restart, "restart-1");
  const terminal = first.value!.terminal!;
  expect(terminal).toEqual({ ...old, terminalId: terminal.terminalId, cols: 100, rows: 30 });
  expect(terminal.terminalId).not.toBe(old.terminalId);
  expect(await ended).toBe("killed");
  expect((await client.command(restart, "restart-1")).value).toEqual({ ...first.value, deduped: true });
  expect((await client.command({ ...restart, cols: 0 }, "restart-2")).error?.reason).toBe("invalid_request");
  expect((await client.command({ type: "terminal_list", threadId: open.threadId }, "list")).value?.terminals)
    .toEqual([terminal]);
  // As goat2-host: clear is accepted for an owned terminal and invalid_request for the removed one.
  expect((await client.command({ type: "terminal_clear", terminalId: terminal.terminalId }, "clear-1")).value)
    .toEqual({ accepted: true });
  expect((await client.command({ type: "terminal_clear", terminalId: old.terminalId }, "clear-2")).error?.reason)
    .toBe("invalid_request");
  expect((await client.command({ ...restart, cols: 80 }, "restart-3")).error?.reason).toBe("invalid_request");
  client.close();
});

it("dedupes only terminal open, and lets repeated list and close see the current terminal records", async () => {
  const world = demoWorld();
  const fake = new FakeHost(world, { connect: "never" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  fake.reconnect();
  const id = "shared-id";
  const first = await client.command(open, id);
  const terminal = first.value!.terminal!;
  expect(first.value).not.toHaveProperty("deduped");
  const second = await client.command({ ...open, cwd: world.threads[open.threadId]!.card.engine.cwd }, id);
  expect(second.value).toEqual({ ...first.value, deduped: true });
  expect((await client.command({ ...open, cols: 90 }, id)).error?.reason).toBe("idempotency_conflict");
  expect((await client.command({ type: "terminal_list", threadId: open.threadId }, id)).value?.terminals).toEqual([terminal]);

  const other = (await client.command(open, "other-open")).value!.terminal!;
  const close = (terminalId: string) => client.command({ type: "terminal_close", terminalId }, id);
  expect((await close(terminal.terminalId)).value).toEqual({ accepted: true });
  expect((await close(other.terminalId)).value).toEqual({ accepted: true });
  expect((await close(terminal.terminalId)).value).toEqual({ accepted: true });
  expect((await client.command({ type: "terminal_list", threadId: open.threadId }, id)).value?.terminals)
    .toEqual([]);
  const ended = await new Promise<FrameOf<TerminalFrame, "terminal_exited">>((resolve) => {
    const stop = client.watchTerminal(terminal.terminalId, grid, (frame) => {
      if (frame.type === "terminal_exited") {
        stop();
        resolve(frame);
      }
    });
  });
  expect(ended.reason).toBe("killed");
  client.close();
});
