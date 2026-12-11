// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import type { RemoteMemoryClient } from "../../host/remoteMemoryClient.ts";
import { RemoteMemoryScope } from "./RemoteMemoryScope.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

function makeHost() {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const transport: Transport = {
    state: "open",
    onFrame(cb) {
      frameCbs.add(cb);
      return () => frameCbs.delete(cb);
    },
    onState(cb) {
      stateCbs.add(cb);
      return () => stateCbs.delete(cb);
    },
    close() {
      for (const cb of stateCbs) cb("closed");
    },
    send(frame: ClientFrame) {
      sent.push(frame);
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { client, transport, sent, frameListenerCount: () => frameCbs.size };
}

const cleanups: Array<() => void> = [];
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
});

describe("RemoteMemoryScope", () => {
  it("rebinds to the new host client and disposes the old listeners when HostProvider swaps clients", () => {
    const hostA = makeHost();
    const hostB = makeHost();
    cleanups.push(() => hostA.client.close(), () => hostB.client.close());

    const captured: Array<{ readonly host: string; readonly remote: RemoteMemoryClient }> = [];
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    const renderWith = (label: string, host: ReturnType<typeof makeHost>) =>
      act(() => {
        root.render(
          <HostProvider
            value={{
              client: host.client,
              now: () => new Date("2026-12-12T00:00:00.000Z"),
              desktop: false,
              build: null,
              transport: host.transport as never,
              rawTransport: host.transport,
            }}
          >
            <RemoteMemoryScope machine={MAC_B}>
              {(remote) => {
                captured.push({ host: label, remote });
                return <div data-remote-memory-ok="" />;
              }}
            </RemoteMemoryScope>
          </HostProvider>,
        );
      });

    renderWith("A", hostA);
    const firstRemote = captured.at(-1)?.remote;
    expect(firstRemote).toBeDefined();
    firstRemote!.watchMemoryStatus(() => {});
    const listenersBeforeSwap = hostA.frameListenerCount();

    // Swap HostProvider to hostB while machine={MAC_B} stays identical.
    renderWith("B", hostB);
    const hostBCaptures = captured.filter((entry) => entry.host === "B");
    expect(hostBCaptures.length).toBeGreaterThan(0);
    // Children must never receive hostA's stale RemoteMemoryClient on any intermediate render for hostB.
    expect(hostBCaptures.every((entry) => entry.remote !== firstRemote)).toBe(true);
    const nextRemote = hostBCaptures.at(-1)?.remote;
    expect(nextRemote).toBeDefined();
    expect(hostA.frameListenerCount()).toBeLessThan(listenersBeforeSwap);

    // Subsequent memory command routes to hostB, never closed/stale hostA.
    const spyA = vi.spyOn(hostA.client, "command");
    const spyB = vi.spyOn(hostB.client, "command");
    void nextRemote!.command({ type: "memory_list_files" } as never);
    expect(spyA).not.toHaveBeenCalled();
    expect(spyB).toHaveBeenCalledWith(expect.objectContaining({ type: "memory_list_files", machine: MAC_B }));
  });
});
