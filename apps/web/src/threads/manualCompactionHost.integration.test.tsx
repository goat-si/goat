// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { useManualCompaction } from "./useManualCompaction.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("sends the footer action through the host's normal followup input", async () => {
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const element = document.createElement("div");
  document.body.append(element);
  const root = createRoot(element);
  const provider = { probe: { slashCommands: [{ name: "compact" }] } } as ServerProviderEntry;
  function Probe() {
    const { onCompact } = useManualCompaction({ threadId: "t-reviewer", provider, disabledReason: null });
    return <button onClick={onCompact}>Compact</button>;
  }
  try {
    await act(async () => { root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Probe /></HostProvider>); });
    await act(async () => { element.querySelector("button")!.click(); });
    await vi.waitFor(() => expect(fake.received.some((frame) => frame.type === "send_input" && frame.threadId === "t-reviewer" && frame.text === "/compact" && frame.mode === "followup")).toBe(true));
  } finally {
    await act(async () => root.unmount());
    client.close();
    element.remove();
  }
});

it("sends a remote thread's /compact to its machine (a send routed like any other)", async () => {
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const element = document.createElement("div");
  document.body.append(element);
  const root = createRoot(element);
  const provider = { probe: { slashCommands: [{ name: "compact" }] } } as ServerProviderEntry;
  const machine = { nodeId: "mbp-hub", name: "jun's MacBook Pro" };
  function Probe() {
    const { onCompact } = useManualCompaction({ threadId: "t-reviewer", machine, provider, disabledReason: null });
    return <button onClick={onCompact}>Compact</button>;
  }
  try {
    await act(async () => { root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Probe /></HostProvider>); });
    await act(async () => { element.querySelector("button")!.click(); });
    await vi.waitFor(() => expect(fake.received.some((frame) => frame.type === "send_input" && frame.threadId === "t-reviewer" && frame.text === "/compact" && frame.machine?.nodeId === "mbp-hub")).toBe(true));
  } finally {
    await act(async () => root.unmount());
    client.close();
    element.remove();
  }
});

