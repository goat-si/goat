// @vitest-environment jsdom
// #4750: an update on a machine where threads are working waits (the host says so per row); the person can
// force it, per machine or for every waiting row, after a confirmation that those threads may be interrupted.
// #4751: a row that moves off a renamed package says so.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandValue } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { OutboxEntry } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { UpdateEverythingDialog } from "./UpdateEverythingDialog.tsx";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: Array<Readonly<Record<string, unknown>>> = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f as unknown as Readonly<Record<string, unknown>>); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  of(type: string) { return this.sent.filter((f) => f["type"] === type); }
  reply(type: string, value: unknown) {
    const reqId = this.of(type).at(-1)?.["reqId"];
    if (typeof reqId !== "string") throw new Error("expected a " + type + " frame");
    for (const cb of this.frames) cb({ type: "command_result", reqId, ok: true, value: value as CommandValue });
  }
}

const row = (id: string, host: string, runtime: string, extra: Record<string, unknown> = {}) => ({
  id, host, machineLabel: host, runtime, kind: "provider_cli", openCodexRole: null,
  currentVersion: "1.0.0", availableVersion: "1.1.0", updateAvailable: true, selectable: true, ...extra,
});
const check = {
  checkedAt: "2026-12-09T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [],
  runtimes: [
    row("busy-box:codex", "busy-box", "codex"),
    row("idle-box:claude", "idle-box", "claude"),
    row("pi-box:pi", "pi-box", "pi", { currentVersion: "0.73.1", availableVersion: "1.8.0", migrateFrom: "@mariozechner/pi-coding-agent" }),
  ],
};
const item = (id: string, host: string, status: string, extra: Record<string, unknown> = {}) => ({
  id, host, target: id.split(":")[1], status, openCodexRole: null, ...extra,
});

const cleanups: Array<() => void> = [];
beforeEach(() => {
  const origRO = globalThis.ResizeObserver;
  const origMM = window.matchMedia;
  const origGA = Element.prototype.getAnimations;
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    value: class { observe() {} unobserve() {} disconnect() {} },
  });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }),
  });
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  cleanups.push(() => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origRO });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: origMM });
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA });
  });
});
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

async function settle() {
  await act(async () => { for (let i = 0; i < 6; i += 1) await Promise.resolve(); });
}

async function open() {
  setWebLocaleForTest("en");
  const transport = new ScriptedTransport();
  let entries: OutboxEntry[] = [];
  const outbox = { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
  const client = new HostClient(transport, { outbox, cache: null, demo: null });
  transport.setState("open");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); client.close(); });
  act(() => {
    root.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <UpdateEverythingDialog open={true} onOpenChange={() => {}} initialTab="runtimes" />
        </HostProvider>
      </V1I18n>,
    );
  });
  act(() => { transport.reply("fleet_update_check", check); });
  await settle();
  return transport;
}

const el = (selector: string) => {
  const found = document.querySelector<HTMLElement>(selector);
  if (!found) throw new Error("expected " + selector);
  return found;
};
const click = (selector: string) => act(() => { el(selector).click(); });

async function applyAndWait(transport: ScriptedTransport) {
  click("[data-fleet-update-apply]");
  await settle();
  const first = transport.of("fleet_update_apply").at(-1);
  expect(first?.["force"]).toBeUndefined();
  act(() => {
    transport.reply("fleet_update_apply", {
      fleetUpdateApply: {
        openCodexOrderEnforced: true, succeeded: 1, failed: 0, skipped: 2, servers: [],
        runtimes: [
          item("busy-box:codex", "busy-box", "skipped", {
            error: "2 threads are working on busy-box, so this update waits until it is idle; Force update now runs it anyway (those threads may be interrupted)",
            waiting: { reason: "busy", busyThreads: 2 },
          }),
          item("pi-box:pi", "pi-box", "skipped", {
            error: "GOAT could not read whether threads are working on pi-box, so this update waits; Force update now runs it anyway (threads there may be interrupted)",
            waiting: { reason: "activity_unknown" },
          }),
          item("idle-box:claude", "idle-box", "updated", { fromVersion: "1.0.0", toVersion: "1.1.0" }),
        ],
      },
    });
  });
  await settle();
}

describe("Force update now (#4750)", () => {
  it("shows rows that waited for working threads and forces them only after the person confirms", async () => {
    const transport = await open();
    await applyAndWait(transport);

    for (const host of ["busy-box", "pi-box"]) click('[data-fleet-machine-toggle="' + host + '"]');
    expect(el('[data-fleet-row="busy-box:codex"] [data-row-status="waiting"]').textContent).toBe("Waiting: 2 threads working");
    expect(el('[data-fleet-row="pi-box:pi"] [data-row-status="waiting"]').textContent).toBe("Waiting: activity unknown");
    expect(el("[data-fleet-waiting]").textContent).toContain("2 updates are waiting");
    expect(document.querySelector('[data-fleet-machine-force="idle-box"]')).toBeNull();

    // Cancel sends nothing.
    click("[data-fleet-force-all]");
    expect(el("[data-fleet-force-confirm]").textContent).toContain("Threads running there may be interrupted");
    expect(el("[data-fleet-force-confirm]").textContent).toContain("busy-box, pi-box");
    click("[data-fleet-force-cancel]");
    await settle();
    expect(transport.of("fleet_update_apply")).toHaveLength(1);

    // One machine: only its waiting row, forced.
    click('[data-fleet-machine-force="busy-box"]');
    expect(el("[data-fleet-force-confirm]").textContent).toContain("busy-box");
    click("[data-fleet-force-confirm-action]");
    await settle();
    const forced = transport.of("fleet_update_apply").at(-1);
    expect(forced?.["force"]).toBe(true);
    expect(forced?.["runtimeIds"]).toEqual(["busy-box:codex"]);
  });

  it("forces every waiting row at once from the dialog line", async () => {
    const transport = await open();
    await applyAndWait(transport);
    click("[data-fleet-force-all]");
    click("[data-fleet-force-confirm-action]");
    await settle();
    const forced = transport.of("fleet_update_apply").at(-1);
    expect(forced?.["force"]).toBe(true);
    expect([...(forced?.["runtimeIds"] as string[])].sort()).toEqual(["busy-box:codex", "pi-box:pi"]);
  });

  it("says when an update moves a runtime off a renamed package (#4751)", async () => {
    await open();
    click('[data-fleet-machine-toggle="pi-box"]');
    expect(el('[data-fleet-migrate="pi-box:pi"]').textContent).toBe(
      "Migrate & update: moves off @mariozechner/pi-coding-agent, which was renamed.",
    );
  });
});

