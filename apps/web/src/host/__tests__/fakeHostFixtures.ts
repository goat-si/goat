import type { ClientRequestCommandBody } from "@goat2/client";
import { tick } from "../client.test-utils.ts";
import { demoWorld } from "../demoWorld.ts";
import { FakeHost, type FakeOptions } from "../fakeHost.ts";
import type { CommandResult, HostFrame } from "../wire.ts";

export function recordHost(host: FakeHost) {
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  const result = (reqId: string) =>
    frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === reqId);

  // Batched sends share a tick. Only command waits for an individual reply.
  const send = (reqId: string, body: ClientRequestCommandBody, clientRequestId = reqId) =>
    host.send({ ...body, reqId, clientRequestId });
  let n = 0;
  const command = async (body: ClientRequestCommandBody, clientRequestId?: string) => {
    const reqId = `r${++n}`;
    send(reqId, body, clientRequestId ?? `c${n}`);
    await tick();
    return result(reqId)!;
  };
  return { host, frames, result, send, command };
}

export async function openCommandHost(options: FakeOptions = {}, world = demoWorld()) {
  const recorder = recordHost(new FakeHost(world, { runStepMs: 60_000, ...options }));
  await tick();
  return recorder;
}
