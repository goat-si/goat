// installReviewHost reads again, each time the connection opens again, what failed while it was down (review r1 P2);
// the Changes tab no longer watches the connection itself.
import { describe, expect, it, vi } from "vitest";
import { AsyncResult } from "effect/reactivity";
import type { HostClient } from "../../../host/client.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry.ts";
import { goat2DiffPreviewInput, installReviewHost, reviewEnvironment } from "./review.ts";

function fakeClient() {
  let connection: "open" | "closed" = "closed";
  const listeners = new Set<() => void>();
  const vcsDiff = vi.fn(async () => {
    if (connection !== "open") throw new Error("Not connected to the host.");
    return { state: "ready", files: [], from: "a", to: "b" };
  });
  const client = {
    getSnapshot: () => ({ connection }),
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    vcsDiff,
  } as unknown as HostClient;
  const setConnection = (next: "open" | "closed") => {
    connection = next;
    for (const listener of [...listeners]) listener();
  };
  return { client, vcsDiff, setConnection, listeners };
}

const input = (threadId: string) =>
  goat2DiffPreviewInput({ cwd: "/repo", threadId, scope: "uncommitted", ignoreWhitespace: true });

describe("installReviewHost reconnect retry", () => {
  it("reads a failed list again once the connection opens, and stops watching when uninstalled", async () => {
    const h = fakeClient();
    const stopHost = installReviewHost(h.client);
    const atom = reviewEnvironment.diffPreview({ environmentId: "goat2", input: input("t-reconnect") } as never);
    const unmount = appAtomRegistry.mount(atom);
    // The read failed while closed (and is now waiting for a reconnect).
    await vi.waitFor(() => expect(AsyncResult.isFailure(appAtomRegistry.get(atom))).toBe(true));
    expect(h.vcsDiff).toHaveBeenCalledTimes(1);

    h.setConnection("open");
    await vi.waitFor(() => expect(h.vcsDiff).toHaveBeenCalledTimes(2));
    // Another notification while still open is no new opening: nothing is read again.
    h.setConnection("open");
    // The retry is queued as a microtask after the notification: flushing microtasks is enough to see it.
    await Promise.resolve();
    await Promise.resolve();
    expect(h.vcsDiff).toHaveBeenCalledTimes(2);

    stopHost();
    expect(h.listeners.size).toBe(0);
    unmount();
  });

  it("skips a queued retry when the host is uninstalled before it runs", async () => {
    const h = fakeClient();
    const stopHost = installReviewHost(h.client);
    const atom = reviewEnvironment.diffPreview({ environmentId: "goat2", input: input("t-reconnect-uninstall") } as never);
    const unmount = appAtomRegistry.mount(atom);
    await vi.waitFor(() => expect(AsyncResult.isFailure(appAtomRegistry.get(atom))).toBe(true));
    expect(h.vcsDiff).toHaveBeenCalledTimes(1);

    h.setConnection("open");
    stopHost();
    await Promise.resolve();
    await Promise.resolve();
    expect(h.vcsDiff).toHaveBeenCalledTimes(1);
    unmount();
  });
});

