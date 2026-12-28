import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createWorkerClient, type Method } from "./worker-rpc";

type Echo = { readonly paint: Method<undefined, string> };

function fakeWorker() {
  const target = new EventTarget();
  const worker = Object.assign(target, { postMessage: vi.fn(), terminate: vi.fn() });
  const answer = (data: unknown) => target.dispatchEvent(new MessageEvent("message", { data }));
  return { worker, answer, client: createWorkerClient<Echo>(worker as unknown as Worker) };
}

describe("createWorkerClient", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("ends a worker that never confirms an aborted call", async () => {
    const { client, worker } = fakeWorker();
    const caller = new AbortController();
    const call = client.call("paint", undefined, { signal: caller.signal });
    caller.abort();
    await expect(call).rejects.toThrow("aborted");
    vi.advanceTimersByTime(29_000);
    expect(worker.terminate).not.toHaveBeenCalled();
    vi.advanceTimersByTime(2_000);
    expect(worker.terminate).toHaveBeenCalledTimes(1);
    await expect(client.call("paint", undefined)).rejects.toMatchObject({ code: "office-timeout" });
  });

  it("keeps a worker that confirms the aborted call", async () => {
    const { client, worker, answer } = fakeWorker();
    const caller = new AbortController();
    const call = client.call("paint", undefined, { signal: caller.signal });
    caller.abort();
    await expect(call).rejects.toThrow("aborted");
    answer({ id: 1, ok: false, superseded: true, message: "The call was aborted" });
    vi.advanceTimersByTime(60_000);
    expect(worker.terminate).not.toHaveBeenCalled();
    const next = client.call("paint", undefined);
    answer({ id: 2, ok: true, value: "drawn", transferred: [] });
    await expect(next).resolves.toBe("drawn");
  });
});
