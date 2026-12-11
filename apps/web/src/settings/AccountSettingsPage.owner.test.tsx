// @vitest-environment jsdom
// Part 10: Settings › Account shows the real owner name, this machine's Pen name and the no-account state, and opens
// the same editor as first run (no pretend sign-in).
import { act, createElement, Fragment } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, beforeAll } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { FirstRunIdentityGate, prefetchFirstRunIdentityViews } from "../onboarding/FirstRunIdentityGate.tsx";
import { AccountSettingsMain } from "./AccountSettingsPage.tsx";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => prefetchFirstRunIdentityViews(), 30_000);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void): () => void { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(): () => void { return () => {}; }
  emit(frame: unknown): void { for (const cb of [...this.frameCbs]) cb(frame as HostFrame); }
  close(): void { this.state = "closed"; }
  last<T extends ClientFrame["type"]>(type: T): Extract<ClientFrame, { type: T }> | undefined {
    return this.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type).at(-1);
  }
}

const since = "2026-12-05T00:00:00.000Z";
let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; document.body.innerHTML = ""; });

async function mount(identity: MachineIdentity) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date(since), desktop: true, build: null },
      children: createElement(Fragment, null, createElement(AccountSettingsMain, { cloudAuthEnabled: false }), createElement(FirstRunIdentityGate)),
    }));
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); };
  for (const sub of transport.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status")) {
    act(() => transport.emit({
      type: "host_status", subId: sub.subId,
      pressure: { level: "ok", since, reasons: [], loadPerCore: 0.2, eventLoopDelayMs: null },
      disk: { level: "ok", since, availableBytes: 80 * 2 ** 30, totalBytes: 256 * 2 ** 30 },
      admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
      machineIdentity: true,
    }));
  }
  await act(async () => { await Promise.resolve(); });
  const read = transport.last("identity_read")!;
  act(() => transport.emit({ type: "command_result", reqId: read.reqId, ok: true, value: { identity } }));
  await act(async () => { await Promise.resolve(); });
  return container;
}

describe("Settings › Account: owner and this machine", () => {
  it("shows the owner, this machine's name and the no-account state, and opens the editor", async () => {
    const container = await mount({ ownerName: "병준", machineName: "home-mac", account: "anonymous", tailscale: "running", machines: 2, needsConfirmation: false });
    const row = container.querySelector<HTMLElement>("[data-account-owner-row]");
    expect(row).not.toBeNull();
    expect(row!.textContent).toContain("병준");
    expect(row!.textContent).toContain("home-mac");
    expect(row!.textContent).toContain("No account · Tailscale only");
    const edit = row!.querySelector<HTMLButtonElement>("[data-account-edit-names]")!;
    await act(async () => { edit.click(); });
    expect(document.body.querySelector('[data-onboarding-step="j0"][data-onboarding-mode="edit"]')).not.toBeNull();
  });
});
