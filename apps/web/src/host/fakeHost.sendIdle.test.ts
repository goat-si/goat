// The demo host's idle-send start window (lane SQ): a run start consumes a pending delayed start, so an input is never
// started twice.
import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame, CommandResult, HostFrame } from "./wire.ts";

it("resume_queue during the start window starts the input once", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000, startDelayMs: 30 });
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
  const sent = await command({ type: "send_input", threadId: "t-copy", text: "hi", mode: "steer" });
  expect(sent.ok).toBe(true);
  expect((await command({ type: "resume_queue", threadId: "t-copy" })).ok).toBe(true);
  await new Promise((resolve) => setTimeout(resolve, 80));
  const inputId = sent.value!.inputId!;
  const starts = host.world.threads["t-copy"]!.lines.filter((l) => l.type === "run.started" && l.inputIds.includes(inputId));
  expect(starts).toHaveLength(1);
});

it("reorder of the waiting rows during the start window keeps the starting input first", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000, startDelayMs: 50 });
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
  const id = async (text: string) => (await command({ type: "send_input", threadId: "t-copy", text, mode: "followup" })).value!.inputId!;
  const [a, b, c] = [await id("a"), await id("b"), await id("c")];
  const r = await command({ type: "reorder_queued", threadId: "t-copy", inputIds: [c, b] });
  expect(r.ok).toBe(true);
  await new Promise((resolve) => setTimeout(resolve, 80));
  const started = host.world.threads["t-copy"]!.lines.filter((l) => l.type === "run.started").map((l) => l.inputIds);
  expect(started.at(-1)).toEqual([a]);
});
