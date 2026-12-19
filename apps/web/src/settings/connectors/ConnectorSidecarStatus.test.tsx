// @vitest-environment jsdom
import type { SidecarSlotView } from "@goat2/client/bot-channels";
import { act, createElement, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import type { BotChannelHostPort, BotChannelHostState } from "../botChannelHostAdapter.ts";
import { ConnectorSidecarStatus } from "./ConnectorSidecarStatus.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

async function mount(node: ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
});

function slot(): SidecarSlotView {
  return {
    settings: {
      slotId: "local-bot", displayName: "Local bot", baseUrl: "http://127.0.0.1:8787", enabled: true,
      effectiveRuntimeMode: "approval-required", allowedSenderIds: ["owner"], openDm: false, allowAttachments: false,
      backpressurePolicy: "drop_newest", hasBearerToken: true,
    },
    pendingInbound: 0,
    summary: {
      id: "local-bot", displayName: "Local bot", baseUrl: "http://127.0.0.1:8787", state: "healthy", healthy: true,
      backpressurePolicy: "drop_newest", consecutiveFailures: 0, reconnectCount: 0, eventsReceived: 1, eventsDropped: 0,
    },
    lastReceipt: { requestId: "req_1", state: "upstream_confirmed", updatedAtMs: 0 },
  };
}

function port(slots: readonly SidecarSlotView[]): BotChannelHostPort {
  return {
    load: vi.fn(async (): Promise<BotChannelHostState> => ({ kind: "ready", connections: [] })),
    listConnections: vi.fn(async () => []),
    getConnection: vi.fn(async () => { throw new Error("unused"); }),
    startOAuth: vi.fn(async () => { throw new Error("unused"); }),
    completeOAuth: vi.fn(async () => { throw new Error("unused"); }),
    configureByob: vi.fn(async () => { throw new Error("unused"); }),
    updateRouting: vi.fn(async () => { throw new Error("unused"); }),
    testPing: vi.fn(async () => { throw new Error("unused"); }),
    reconnect: vi.fn(async () => { throw new Error("unused"); }),
    disconnect: vi.fn(async () => { throw new Error("unused"); }),
    removeConnection: vi.fn(async () => { throw new Error("unused"); }),
    issueLinkCode: vi.fn(async () => { throw new Error("unused"); }),
    unlinkUser: vi.fn(async () => { throw new Error("unused"); }),
    listScopes: vi.fn(async () => []),
    sidecarsAvailable: vi.fn(async () => true),
    listSidecarSlots: vi.fn(async () => slots),
    upsertSidecarSlot: vi.fn(async () => { throw new Error("unused"); }),
    reconnectSidecarSlot: vi.fn(async () => { throw new Error("unused"); }),
    stopAndRestartSidecarSlot: vi.fn(async () => { throw new Error("unused"); }),
    removeSidecarSlot: vi.fn(async () => { throw new Error("unused"); }),
  };
}

describe("ConnectorSidecarStatus", () => {
  it("shows the live sidecar summary row for the connector slot id", async () => {
    setWebLocaleForTest("en");
    const host = await mount(createElement(ConnectorSidecarStatus, { slotId: "local-bot", port: port([slot()]) }));
    expect(host.querySelector('[data-connector-sidecar="local-bot"]')).not.toBeNull();
    expect(host.querySelector("[data-sidecar-summary-line]")?.textContent).toContain("Local bot");
    expect(host.querySelector('[data-sidecar-state="healthy"]')?.textContent).toContain("Healthy");
    expect(host.textContent).not.toContain("stored-token");
  });

  it("says when the host has no slot with that id", async () => {
    setWebLocaleForTest("en");
    const host = await mount(createElement(ConnectorSidecarStatus, { slotId: "missing", port: port([slot()]) }));
    expect(host.querySelector("[data-connector-sidecar-missing]")?.textContent).toContain("not on this host");
    expect(host.querySelector("[data-sidecar-summary-line]")).toBeNull();
  });
});
