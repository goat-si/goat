// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandValue } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { fleetUpdateProbe } from "../../../../host/fleetUpdateProbe.ts";
import type {
  FleetAppOrServerUpdateItem,
  FleetRuntimeUpdateItem,
  FleetUpdateApplyResult,
  FleetUpdateCheckResult,
  OpenCodexSyncResult,
} from "../../../../host/fleetUpdateRpc.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { OutboxEntry } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { UpdateEverythingDialog } from "./UpdateEverythingDialog.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  sent: Array<Record<string, unknown>> = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) {
    this.sent.push(f as unknown as Record<string, unknown>);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frames.add(cb);
    return () => this.frames.delete(cb);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.states.add(cb);
    return () => this.states.delete(cb);
  }
  close() {
    this.state = "closed";
  }
  emit(f: HostFrame) {
    for (const cb of this.frames) cb(f);
  }
  lastReqId(type: string): string {
    const reqId = this.sent.filter((f) => f["type"] === type).at(-1)?.["reqId"];
    if (typeof reqId !== "string") throw new Error(`Missing "${type}" frame reqId`);
    return reqId;
  }
  replyOk(reqId: string, value: unknown) {
    this.emit({ type: "command_result", reqId, ok: true, value: value as unknown as CommandValue });
  }
}

const memoryOutbox = () => {
  let entries: OutboxEntry[] = [];
  return {
    load: () => entries,
    save: (next: OutboxEntry[]) => {
      entries = next;
    },
  };
};

function installDomShims(): () => void {
  const origRO = globalThis.ResizeObserver;
  const origMM = window.matchMedia;
  const origGA = Element.prototype.getAnimations;
  class NoopResizeObserver implements ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: NoopResizeObserver });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }),
  });
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  return () => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origRO });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: origMM });
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA });
  };
}

const cleanups: Array<() => void> = [];

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

function mountDialog(element: ReactElement) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryOutbox(), cache: null, demo: null });
  cleanups.push(() => client.close());
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          {element}
        </HostProvider>
      </V1I18n>,
    );
  });
  return { transport, client, container };
}

const makeApp = (): FleetAppOrServerUpdateItem => ({
  id: "app:local",
  kind: "app",
  hostId: "local",
  hostName: "MacBook Pro",
  transport: "local",
  currentVersion: "0.24.0",
  targetVersion: "0.25.0",
  status: "update_available",
  needsPrepare: false,
  error: null,
  isHome: true,
});

const makeRuntime = (): FleetRuntimeUpdateItem => ({
  id: "runtime:local:opencodex",
  hostId: "local",
  hostName: "MacBook Pro",
  isHome: true,
  runtime: "opencodex",
  runtimeLabel: "OpenCodex",
  currentVersion: "0.11.0",
  targetVersion: "0.12.0",
  updateCommand: "npm i -g opencodex@latest",
  status: "update_available",
  error: null,
});

const makeSnapshot = (over: Partial<FleetUpdateCheckResult> = {}): FleetUpdateCheckResult => ({
  checkedAt: "2026-12-06T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [makeApp()],
  runtimes: [makeRuntime()],
  ...over,
});

let restoreShims: (() => void) | null = null;

beforeEach(() => {
  setWebLocaleForTest("en");
  restoreShims = installDomShims();
});

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  restoreShims?.();
  restoreShims = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("UpdateEverythingDialog — try/finally throw recovery (P1-7)", () => {
  it("unlocks Update button and applyingRef when client.fleetUpdateApply throws, allowing immediate retry", async () => {
    const snapshot = makeSnapshot();
    const { client } = mountDialog(
      <UpdateEverythingDialog open initialTab="app_and_servers" initialCheck={snapshot} onOpenChange={() => {}} />,
    );
    await flushMicrotasks();

    const applySpy = vi
      .spyOn(client, "fleetUpdateApply")
      .mockRejectedValueOnce(new Error("Transport disconnected"))
      .mockResolvedValueOnce({
        ok: true,
        value: {
          openCodexOrderEnforced: false,
          results: [{ id: "app:local", ok: true, status: "succeeded", updatedVersion: "0.25.0", error: null }],
        } satisfies FleetUpdateApplyResult,
      });

    const applyBtn = () => document.querySelector<HTMLButtonElement>("[data-fleet-update-apply]")!;
    expect(applyBtn().disabled).toBe(false);

    // First click rejects — must NOT permanently lock applyingRef/isApplying.
    await act(async () => {
      applyBtn().click();
    });
    await flushMicrotasks();

    expect(applySpy).toHaveBeenCalledTimes(1);
    expect(applyBtn().disabled).toBe(false);
    expect(document.querySelector("[data-fleet-apply-error]")?.textContent).toContain("Transport disconnected");

    // Second click must invoke fleetUpdateApply again and succeed.
    await act(async () => {
      applyBtn().click();
    });
    await flushMicrotasks();

    expect(applySpy).toHaveBeenCalledTimes(2);
    expect(document.querySelector("[data-fleet-apply-error]")).toBeNull();
  });

  it("unlocks Refresh button and forcedCheckRef when fleetUpdateProbe(client).request throws", async () => {
    const emptySnapshot = makeSnapshot({ appAndServers: [], runtimes: [] });
    const { client } = mountDialog(
      <UpdateEverythingDialog open initialTab="app_and_servers" initialCheck={emptySnapshot} onOpenChange={() => {}} />,
    );
    await flushMicrotasks();

    const probe = fleetUpdateProbe(client);
    const requestSpy = vi
      .spyOn(probe, "request")
      .mockRejectedValueOnce(new Error("Probe transport error"))
      .mockResolvedValueOnce({ ok: true, value: makeSnapshot() });

    const refreshBtn = () =>
      Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find((btn) =>
        btn.textContent?.includes("Check again"),
      )!;
    expect(refreshBtn().disabled).toBe(false);

    await act(async () => {
      refreshBtn().click();
    });
    await flushMicrotasks();

    expect(requestSpy).toHaveBeenCalledTimes(1);
    expect(refreshBtn().disabled).toBe(false);
    expect(document.querySelector("[data-fleet-check-warning]")?.textContent).toContain("Probe transport error");

    await act(async () => {
      refreshBtn().click();
    });
    await flushMicrotasks();

    expect(requestSpy).toHaveBeenCalledTimes(2);
    expect(document.querySelector("[data-fleet-check-warning]")).toBeNull();
  });

  it("recovers OpenCodex Sync button when client.openCodexSync throws", async () => {
    const snapshot = makeSnapshot();
    const { client } = mountDialog(
      <UpdateEverythingDialog open initialTab="runtimes" initialCheck={snapshot} onOpenChange={() => {}} />,
    );
    await flushMicrotasks();

    const syncSpy = vi
      .spyOn(client, "openCodexSync")
      .mockRejectedValueOnce(new Error("Sync socket closed"))
      .mockResolvedValueOnce({
        ok: true,
        value: {
          syncedHosts: ["local"],
          failedHosts: [],
          deferredHosts: [],
          unknownHosts: [],
          modelsLoaded: 3,
        } satisfies OpenCodexSyncResult,
      });

    const syncBtn = () =>
      Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find((btn) =>
        btn.textContent?.toLowerCase().includes("sync"),
      )!;
    expect(syncBtn()).toBeDefined();
    expect(syncBtn().disabled).toBe(false);

    await act(async () => {
      syncBtn().click();
    });
    await flushMicrotasks();

    expect(syncSpy).toHaveBeenCalledTimes(1);
    expect(syncBtn().disabled).toBe(false);

    await act(async () => {
      syncBtn().click();
    });
    await flushMicrotasks();

    expect(syncSpy).toHaveBeenCalledTimes(2);
  });
});
