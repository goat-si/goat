import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { OfficePackReply } from "./officePackProtocol.ts";
import { createOfficePackSession } from "./officePackSession.ts";

function open() {
  const workers: (EventTarget & { postMessage: ReturnType<typeof vi.fn>; terminate: ReturnType<typeof vi.fn> })[] = [];
  const session = createOfficePackSession("office", () => {
    const worker = Object.assign(new EventTarget(), { postMessage: vi.fn(), terminate: vi.fn() });
    workers.push(worker);
    return worker as unknown as Worker;
  });
  session.subscribe(() => undefined);
  const say = (data: OfficePackReply, index = workers.length - 1) => workers[index]!.dispatchEvent(new MessageEvent("message", { data }));
  return { session, workers, say };
}

const progress = (receivedBytes: number): OfficePackReply => ({ type: "progress", receivedBytes, totalBytes: 100 });
const ready: OfficePackReply = { type: "ready", files: {}, saved: true };

describe("a pack download that goes silent", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("is ended by the page, and trying again tells the next worker about it", () => {
    const { session, workers, say } = open();
    say(progress(36));
    vi.advanceTimersByTime(44_000);
    expect(session.snapshot().status).toBe("downloading");
    vi.advanceTimersByTime(1_000);
    expect(session.snapshot()).toEqual({ status: "error", code: "office-pack-interrupted" });
    expect(workers[0]!.terminate).toHaveBeenCalledTimes(1);

    session.retry();
    expect(workers.map((worker) => worker.postMessage.mock.calls[0]![0].withoutStorage)).toEqual([false, true]);
    say(progress(99), 0);
    expect(session.snapshot().status).toBe("checking");
    say(ready);
    vi.advanceTimersByTime(600_000);
    expect(session.snapshot().status).toBe("ready");

    // Until the app starts again, even when a file has to come once more.
    session.reportDamaged();
    session.retry();
    expect(workers[2]!.postMessage.mock.calls[0]![0]).toEqual({ pack: "office", recheck: true, withoutStorage: true });
  });

  it("is also ended when the worker never says anything", () => {
    const { session } = open();
    vi.advanceTimersByTime(45_000);
    expect(session.snapshot().status).toBe("error");
  });

  it("does not cut off a slow download that moves", () => {
    const { session, workers, say } = open();
    for (let received = 1; received <= 20; received++) {
      say(progress(received));
      vi.advanceTimersByTime(44_000);
    }
    say({ type: "working" });
    vi.advanceTimersByTime(44_000);
    expect(session.snapshot()).toEqual({ status: "downloading", receivedBytes: 20, totalBytes: 100 });
    expect(workers[0]!.terminate).not.toHaveBeenCalled();
  });

  it("lets a window wait as long as the other one moves, and longer than that one may be silent", () => {
    const { session, say } = open();
    for (let turn = 0; turn < 20; turn++) {
      say({ type: "waiting" });
      vi.advanceTimersByTime(74_000);
    }
    expect(session.snapshot().status).toBe("checking");
    vi.advanceTimersByTime(1_000);
    expect(session.snapshot().status).toBe("error");
  });
});
