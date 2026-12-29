// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectionState } from "../host/transport.ts";
import { fleetUpdateProbe } from "../host/fleetUpdateProbe.ts";
import type {
  FleetRuntimeUpdateItem,
  FleetUpdateApplyResult,
  FleetUpdateCheckResult,
  OpenCodexSyncResult,
} from "../host/fleetUpdateRpc.ts";
import { UpdateEverythingDialog } from "./UpdateEverythingDialog.tsx";
import {
  type DialogFixture, setupDialog, flushMicrotasks, makeApp, makeCheck, ScriptedTransport,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog({ legacyMedia: true, resetLocale: false });
  return dialogFixture.cleanup;
});

// Recovery starts on an already open connection. Closing it never notifies state subscribers.
class RecoveryTransport extends ScriptedTransport {
  override state: ConnectionState = "open";
  override close() { this.state = "closed"; }
}

function mountDialog(element: ReactElement) {
  return dialogFixture.mountWithHost(element, { transport: new RecoveryTransport(), open: false });
}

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

const makeSnapshot = (over: Partial<FleetUpdateCheckResult> = {}) => makeCheck({
  checkedAt: "2026-12-06T12:00:00.000Z",
  appAndServers: [makeApp()],
  runtimes: [makeRuntime()],
  ...over,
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
        } as unknown as OpenCodexSyncResult,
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
