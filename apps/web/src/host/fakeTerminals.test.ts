import { expect, it } from "vitest";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { FakeTerminals } from "./fakeTerminals.ts";
import { memoryStorage } from "./outbox.ts";
import type { FrameOf, TerminalCursor, TerminalFrame } from "./wire.ts";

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

it("refuses an invalid grid and keeps input stopped until a valid view resubscribes", () => {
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
    { code: "terminal_error", message: terminalId + ": input stopped: the terminal core is not keeping up; open the terminal view again" },
    { code: "terminal_error", subId: "zero-cols", message: terminalId + ": cols and rows must be at least 1" },
    { code: "terminal_error", subId: "zero-rows", message: terminalId + ": cols and rows must be at least 1" },
    { code: "terminal_error", message: terminalId + ": input stopped after an overflow; open the terminal view again" },
  ]);
  expect(output().at(-1)?.cursor).toEqual(after);
  subscribe("new", after);
  write("allowed");
  drain();
  expect(output().filter((frame) => frame.subId === "new").map((frame) => frame.data)).toEqual(["", "allowed"]);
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
    .toEqual([{ ...terminal, live: false }, { ...other, live: false }]);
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
