// The demo host's TUI hand-off follows goat2-host (core/actor.rs open_tui, check_tui_free): the terminal-drawer e2e relies
// on it (P3-T TUI hand-off).
import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame, CommandResult, HostFrame } from "./wire.ts";

async function setup() {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 0));
  let n = 0;
  const command = async (body: Record<string, unknown>): Promise<CommandResult> => {
    const reqId = `r${++n}`;
    host.send({ ...body, reqId, clientRequestId: `c${n}` } as unknown as ClientFrame);
    await new Promise((resolve) => setTimeout(resolve, 0));
    return frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === reqId)!;
  };
  return { host, command };
}
const grid = { cols: 120, rows: 30 };
const HELD = "This session is open in the terminal. Close it or send from there.";

it("refuses the hand-off without a native session, for other engines, for a busy thread and for a bad grid", async () => {
  const { host, command } = await setup();
  const open = (threadId: string, size = grid) => command({ type: "terminal_open_tui", threadId, ...size });
  expect((await open("t-copy")).error).toMatchObject({ reason: "not_allowed", message: "Send a message in this thread to create an engine session first." });
  host.setEngineRef("t-copy", { driver: "grok", id: "g-1" });
  expect((await open("t-copy")).error).toMatchObject({ reason: "not_available", message: "This engine has no terminal UI to resume" });
  host.setEngineRef("t-billing", { driver: "codex", id: "c-1" });
  expect((await open("t-billing")).error).toMatchObject({ reason: "not_allowed", message: expect.stringMatching(/^Wait for the current run/) });
  expect((await open("t-copy", { cols: 0, rows: 30 })).error?.reason).toBe("invalid_request");
  expect(host.terminals.list("t-copy")).toEqual([]);
});

it("opens the CLI as a thread terminal, refuses sends and a second hand-off while it runs, and lets the next send run once it is closed", async () => {
  const { host, command } = await setup();
  host.setEngineRef("t-copy", { driver: "codex", id: "019d-copy" });
  const opened = await command({ type: "terminal_open_tui", threadId: "t-copy", ...grid });
  expect(opened.ok).toBe(true);
  const terminal = opened.value!.terminal!;
  // As goat2-host lists it: the program's absolute path and the display arguments, hc's empty title.
  expect(terminal).toMatchObject({ threadId: "t-copy", argv: ["/opt/homebrew/bin/codex", "resume", "019d-copy"], title: "", live: true });
  expect(host.terminals.list("t-copy")).toEqual([terminal]);

  const held = await command({ type: "send_input", threadId: "t-copy", text: "hi", mode: "followup" });
  expect(held.error).toMatchObject({ reason: "not_allowed", message: HELD });
  expect(host.world.threads["t-copy"]!.lines.some((line) => line.type === "input.accepted")).toBe(false);
  expect((await command({ type: "terminal_open_tui", threadId: "t-copy", ...grid })).error).toMatchObject({ reason: "not_allowed", message: HELD });
  // The queue stays held too (core/actor.rs ResumeQueue checks the TUI first).
  expect((await command({ type: "resume_queue", threadId: "t-copy" })).error).toMatchObject({ reason: "not_allowed", message: HELD });

  expect((await command({ type: "terminal_close", terminalId: terminal.terminalId })).ok).toBe(true);
  expect((await command({ type: "resume_queue", threadId: "t-copy" })).ok).toBe(true);
  const sent = await command({ type: "send_input", threadId: "t-copy", text: "hi", mode: "followup" });
  expect(sent.ok).toBe(true);
});

it("releases the session when the TUI exits on its own (Claude)", async () => {
  const { host, command } = await setup();
  host.setEngineRef("t-cron", { driver: "claudeAgent", id: "s-cron" });
  const terminal = (await command({ type: "terminal_open_tui", threadId: "t-cron", ...grid })).value!.terminal!;
  expect(terminal).toMatchObject({ argv: ["/opt/homebrew/bin/claude", "--resume", "s-cron"], title: "" });
  host.terminals.end(terminal.terminalId, "exited");
  expect((await command({ type: "send_input", threadId: "t-cron", text: "again", mode: "followup" })).ok).toBe(true);
});

it("reruns a send refused while the TUI held the session when it is resent with the same request id (goat2-host e2a1add82a9)", async () => {
  const { host, command } = await setup();
  host.setEngineRef("t-copy", { driver: "codex", id: "019d-copy" });
  const terminal = (await command({ type: "terminal_open_tui", threadId: "t-copy", ...grid })).value!.terminal!;
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  const resend = async (reqId: string, text = "hi") => {
    host.send({ type: "send_input", threadId: "t-copy", text, mode: "followup", reqId, clientRequestId: "resend-1" } as unknown as ClientFrame);
    await new Promise((resolve) => setTimeout(resolve, 0));
    return frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === reqId)!;
  };
  expect((await resend("a")).error).toMatchObject({ reason: "not_allowed", message: HELD });
  // Still held: the same id is refused again (rerun, not replayed as accepted).
  expect((await resend("b")).error).toMatchObject({ reason: "not_allowed", message: HELD });
  // Other arguments under the same id still conflict.
  expect((await resend("c", "other")).error?.reason).toBe("idempotency_conflict");
  expect((await command({ type: "terminal_close", terminalId: terminal.terminalId })).ok).toBe(true);
  const sent = await resend("d");
  expect(sent.ok).toBe(true);
  expect(sent.value?.deduped).toBeUndefined();
  // Once accepted, a repeat is the cached answer.
  expect((await resend("e")).value?.deduped).toBe(true);
});
