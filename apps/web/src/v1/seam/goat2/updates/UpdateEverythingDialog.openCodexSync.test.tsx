// @vitest-environment jsdom
// What the Update dialog says about OpenCodex Children that a sync left out (P1-03.1): each one is named with why, and
// one whose answer never came says the sync may have run there.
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
  replyToLast(type: string, value: unknown) {
    const reqId = this.sent.filter((f) => f["type"] === type).at(-1)?.["reqId"];
    if (typeof reqId !== "string") throw new Error("expected a " + type + " frame");
    for (const cb of this.frames) cb({ type: "command_result", reqId, ok: true, value: value as CommandValue });
  }
  replyToLastCheck(value: unknown) {
    const reqId = this.sent.filter((f) => f["type"] === "fleet_update_check").at(-1)?.["reqId"];
    if (typeof reqId !== "string") throw new Error("expected a fleet_update_check frame");
    for (const cb of this.frames) cb({ type: "command_result", reqId, ok: true, value: value as CommandValue });
  }
}

// Rows exactly as goat2-host serializes FleetRuntimeUpdateEntry.
const hostRuntime = (runtime: string, over: Record<string, unknown>) => ({
  id: "dev-studio:" + runtime, host: "pen-macstudio", machineLabel: "macstudio", runtime,
  kind: "provider_cli", openCodexRole: null, currentVersion: "1.0.0", ...over,
});
const unknownLatest = { updateAvailable: false, selectable: false, reason: "latest_version_unknown" };
const hostCheck = {
  checkedAt: "2026-12-03T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [],
  runtimes: [
    hostRuntime("claude", unknownLatest),
    hostRuntime("cursor", unknownLatest),
    hostRuntime("codex", { availableVersion: "1.1.0", updateAvailable: true, selectable: true }),
  ],
};

const cleanups: Array<() => void> = [];
beforeEach(() => {
  setWebLocaleForTest("en");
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

async function openDialogWith(check: unknown): Promise<ScriptedTransport> {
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
          <UpdateEverythingDialog open={true} onOpenChange={() => {}} />
        </HostProvider>
      </V1I18n>,
    );
  });
  act(() => { transport.replyToLastCheck(check); });
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
  return transport;
}

describe("OpenCodex sync in the Update dialog", () => {
  it("names each Child it left out and why, and one whose answer never came", async () => {
    const transport = await openDialogWith(hostCheck);
    act(() => { document.querySelector<HTMLButtonElement>('[data-fleet-tab="runtimes"]')?.click(); });
    act(() => { document.querySelector<HTMLButtonElement>("[data-opencodex-sync-btn]")?.click(); });
    act(() => {
      transport.replyToLast("opencodex_sync", {
        opencodexSync: {
          homeHost: "macstudio", syncedHosts: ["macstudio"], modelsLoaded: 14,
          failedHosts: [
            {
              host: "elsewhere", role: "child", linkMismatch: "other_link",
              error: "it is not on this Home's link any more (other_link); nothing was changed there",
            },
          ],
          deferredHosts: [
            { host: "cc-04", reason: "busy", busyThreads: 2 },
            { host: "laptop", reason: "not_fenced" },
            { host: "old-box", reason: "opencodex_too_old" },
            { host: "new-box", reason: "a_reason_from_a_newer_host" },
          ],
          unknownHosts: [{ host: "cc-05", cause: "timed_out" }],
        },
      });
    });
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    // The summary counts the failure; each Child left out is named with why.
    expect(document.querySelector('[data-opencodex-sync-status="partial"]')?.textContent).toBe(
      "Loaded 14 models, but 1 host failed to sync.",
    );
    const line = (attr: string, value: string) =>
      document.querySelector('[data-opencodex-sync-' + attr + '="' + value + '"]')?.textContent;
    expect(line("deferred", "busy")).toBe("cc-04 was not synced: threads are working there. Sync again when it is idle.");
    expect(line("deferred", "not_fenced")).toBe(
      "laptop was not synced: GOAT cannot pause its work over Pen. Sync it by hand while nothing works there; a sync ends running turns.",
    );
    expect(line("deferred", "opencodex_too_old")).toBe(
      "old-box was not synced: update OpenCodex on it to 2.93.0 or later first.",
    );
    expect(line("deferred", "a_reason_from_a_newer_host")).toBe("new-box was not synced: a_reason_from_a_newer_host");
    expect(line("failed", "other_link")).toBe(
      "elsewhere was not synced: it is not on this Home's link any more (other_link); nothing was changed there",
    );
    expect(line("unknown", "timed_out")).toBe(
      "cc-05 did not answer, so the sync may have run there. Check it before you sync again.",
    );
  });
});
