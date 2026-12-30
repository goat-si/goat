// @vitest-environment jsdom
// Red->Green verification for P0-5:
// 1. Strict tab-scoped selection, select-all, count, and fleet_update_apply payload (Apps vs Runtimes).
// 2. Hub-first UI guard on the Apps tab blocking standalone Child server updates while Hub is outdated/failed.
import { act } from "react";
import { beforeEach, describe, expect, it } from "vitest";
import type { DesktopUpdateState } from "../env.d.ts";
import type {
  FleetAppOrServerUpdateItem,
  FleetRuntimeUpdateItem,
  FleetUpdateApplyResult,
  FleetUpdateCheckResult,
} from "../host/fleetUpdateRpc.ts";
import { UpdateEverythingDialog, type UpdateEverythingDialogProps } from "./UpdateEverythingDialog.tsx";
import {
  type DialogFixture, setupDialog, desktopState as makeDesktopState, flushMicrotasks, getRowCheckbox, getTab,
  INSTALLED, makeCheck as makeFleetCheck, NEXT,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog();
  return dialogFixture.cleanup;
});

const makeServer = (
  id: string,
  hostId: string,
  over: Partial<FleetAppOrServerUpdateItem> = {},
): FleetAppOrServerUpdateItem => ({
  id,
  kind: "server",
  hostId,
  hostName: hostId,
  transport: "pen",
  currentVersion: INSTALLED,
  targetVersion: NEXT,
  status: "update_available",
  needsPrepare: false,
  error: null,
  isHome: false,
  ...over,
});

const makeHubServer = (over: Partial<FleetAppOrServerUpdateItem> = {}) =>
  makeServer("local:server", "local", { hostName: "mbp-hub", transport: "local", isHome: true, ...over });

const makeRuntime = (
  id: string,
  hostId: string,
  runtime: string,
  runtimeLabel: string,
): FleetRuntimeUpdateItem => ({
  id,
  hostId,
  hostName: hostId === "local" ? "mbp-hub" : hostId,
  isHome: hostId === "local",
  runtime,
  runtimeLabel,
  currentVersion: "1.0.0",
  targetVersion: "1.1.0",
  status: "update_available",
  error: null,
});

const makeCheck = (over: Partial<FleetUpdateCheckResult> = {}) =>
  makeFleetCheck({ checkedAt: "2026-12-06T02:00:00.000Z", ...over });

const desktopState = (over: Partial<DesktopUpdateState>) =>
  makeDesktopState({ checkedAt: "2026-12-06T01:59:00.000Z", ...over });

async function mountOpenDialog(
  snapshot: FleetUpdateCheckResult,
  props: Partial<UpdateEverythingDialogProps> = {},
) {
  const { transport, client } = dialogFixture.mountWithHost(
    <UpdateEverythingDialog open onOpenChange={() => {}} {...props} />,
  );
  await transport.replyAndFlush("fleet_update_check", snapshot, 3);
  return { transport, client };
}

const getApplyBtn = () =>
  document.querySelector<HTMLButtonElement>("[data-fleet-update-apply]")!;
const getSelectAllCheckbox = () =>
  document.querySelector<HTMLElement>('[data-fleet-select-all] [data-slot="checkbox"]')!;

const bothTabs = () => makeCheck({
  appAndServers: [
    makeHubServer({ status: "up_to_date", currentVersion: NEXT, targetVersion: NEXT }),
    makeServer("server:cc-01", "cc-01"),
    makeServer("server:studio-mac", "studio-mac"),
  ],
  runtimes: [
    makeRuntime("runtime:local:codex", "local", "codex", "Codex"),
    makeRuntime("runtime:cc-01:claude", "cc-01", "claude", "Claude"),
  ],
});

describe("UpdateEverythingDialog tab-scoped updates & Hub-first guard", () => {
  it("opens on a staged app update before other runtimes without overriding the user's tab", async () => {
    const { push } = dialogFixture.installBridge(desktopState({ status: "ready", preStaged: true, stagedVersion: NEXT, availableVersion: NEXT }));
    await mountOpenDialog(makeCheck({ runtimes: [makeRuntime("runtime:local:codex", "local", "codex", "Codex")] }));
    expect(getTab("app_and_servers").getAttribute("aria-selected")).toBe("true");
    act(() => { getTab("runtimes").click(); });
    push(desktopState({ status: "ready", preStaged: true, stagedVersion: NEXT, availableVersion: NEXT }));
    expect(getTab("runtimes").getAttribute("aria-selected")).toBe("true");
  });
  it("Apps tab apply sends ONLY serverIds and zero runtimeIds even when runtimes are checked on the other tab", async () => {
    const { transport } = await mountOpenDialog(bothTabs());

    // Starts on App & servers tab: footer counts ONLY the 2 servers, NOT the 2 runtimes.
    expect(getTab("app_and_servers").getAttribute("aria-selected")).toBe("true");
    expect(getApplyBtn().textContent).toBe("Update 2");

    // Select-all on Apps tab toggles ONLY Apps/servers without touching Runtimes.
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn()).toBeNull();
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn().textContent).toBe("Update 2");

    // Clicking Apply on Apps tab sends ONLY serverIds, zero runtimeIds.
    act(() => { getApplyBtn().click(); });
    const frame = transport.framesOf("fleet_update_apply").at(-1)!;
    expect(frame["serverIds"]).toEqual(["server:cc-01", "server:studio-mac"]);
    expect(frame["runtimeIds"]).toEqual([]);

    // Resolve server updates, then verify Runtimes tab still has its 2 checked items untouched.
    await transport.replyAndFlush("fleet_update_apply", {
      openCodexOrderEnforced: false,
      results: [
        { id: "server:cc-01", ok: true, status: "succeeded", updatedVersion: NEXT },
        { id: "server:studio-mac", ok: true, status: "succeeded", updatedVersion: NEXT },
      ],
    } satisfies FleetUpdateApplyResult, 3);
    expect(getApplyBtn()).toBeNull();

    act(() => { getTab("runtimes").click(); });
    expect(getApplyBtn().textContent).toBe("Update 2");
    expect(getApplyBtn().disabled).toBe(false);
  });

  it("Runtimes tab apply sends ONLY runtimeIds and zero serverIds even when servers are checked on the other tab", async () => {
    const { transport } = await mountOpenDialog(bothTabs(), { initialTab: "runtimes" });

    // On Runtimes tab: footer counts ONLY the 2 runtimes, NOT the 2 servers.
    expect(getTab("runtimes").getAttribute("aria-selected")).toBe("true");
    expect(getApplyBtn().textContent).toBe("Update 2");

    // Select-all on Runtimes tab clears ONLY runtimes; the empty selection has no apply action.
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn()).toBeNull();
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn().textContent).toBe("Update 2");

    // Clicking Apply on Runtimes tab sends ONLY runtimeIds, zero serverIds.
    act(() => { getApplyBtn().click(); });
    const frame = transport.framesOf("fleet_update_apply").at(-1)!;
    expect(frame["serverIds"]).toEqual([]);
    expect(frame["runtimeIds"]).toEqual(["runtime:cc-01:claude", "runtime:local:codex"]);

    await transport.replyAndFlush("fleet_update_apply", {
      openCodexOrderEnforced: false,
      results: [
        { id: "runtime:cc-01:claude", ok: true, status: "succeeded", updatedVersion: "1.1.0" },
        { id: "runtime:local:codex", ok: true, status: "succeeded", updatedVersion: "1.1.0" },
      ],
    } satisfies FleetUpdateApplyResult, 3);
    expect(getApplyBtn()).toBeNull();

    // Switching back to Apps tab: both servers are still checked and ready.
    act(() => { getTab("app_and_servers").click(); });
    expect(getApplyBtn().textContent).toBe("Update 2");
    expect(getApplyBtn().disabled).toBe(false);
  });

  it("blocks Child server updates when the Desktop App Hub has an available or downloaded update, and unlocks once Hub is up to date", async () => {
    const { bridge, push } = dialogFixture.installBridge(
      desktopState({ status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT, downloadPercent: 100 }),
    );
    const snapshot = makeCheck({
      appAndServers: [
        makeHubServer({ status: "up_to_date", currentVersion: NEXT, targetVersion: NEXT }),
        makeServer("server:cc-01", "cc-01"),
      ],
      runtimes: [makeRuntime("runtime:cc-01:codex", "cc-01", "codex", "Codex")],
    });
    const { transport } = await mountOpenDialog(snapshot);

    // Hub-first banner visible; Child server checkbox disabled; footer restarts Desktop App instead of updating Child.
    expect(document.querySelector("[data-fleet-hub-first-guard]")).not.toBeNull();
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).toBe("true");
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-checked")).toBe("false");
    expect(getApplyBtn().textContent).toBe("Restart to update");

    await act(async () => { getApplyBtn().click(); });
    expect(bridge.installUpdate).toHaveBeenCalledTimes(1);
    expect(transport.framesOf("fleet_update_apply")).toHaveLength(0);

    // Switching to Runtimes tab must NOT show Desktop App's "Restart to update" and still allows updating runtimes.
    act(() => { getTab("runtimes").click(); });
    expect(getApplyBtn().textContent).toBe("Update 1");
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn()).toBeNull();

    // Back to Apps tab: once Desktop App becomes up-to-date, Child server unlocks.
    act(() => { getTab("app_and_servers").click(); });
    push(desktopState({ status: "up-to-date", currentVersion: NEXT }));
    await flushMicrotasks();
    expect(document.querySelector("[data-fleet-hub-first-guard]")).toBeNull();
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).not.toBe("true");
    expect(getApplyBtn().textContent).toBe("Update 1");
  });

  it.each(["error_disk_space", "error_permission", "error_translocated_or_readonly", "timeout_stalled"] as const)(
    "keeps Child server updates blocked while the Desktop App Hub update failed with %s",
    async (status) => {
      dialogFixture.installBridge(desktopState({ status, errorContext: "download", availableVersion: NEXT, canRetry: true }));
      const snapshot = makeCheck({
        appAndServers: [
          makeHubServer({ status: "up_to_date", currentVersion: NEXT, targetVersion: NEXT }),
          makeServer("server:cc-01", "cc-01"),
        ],
      });
      await mountOpenDialog(snapshot);
      expect(document.querySelector("[data-fleet-hub-first-guard]")).not.toBeNull();
      expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).toBe("true");
    },
  );

  it("blocks Child server updates while Hub server has an available or failed update, and unlocks Child after Hub succeeds", async () => {
    const snapshot = makeCheck({
      appAndServers: [
        makeHubServer(),
        makeServer("server:cc-01", "cc-01"),
      ],
      runtimes: [makeRuntime("runtime:cc-01:codex", "cc-01", "codex", "Codex")],
    });
    const { transport } = await mountOpenDialog(snapshot);

    // Hub server is selectable; Child server is guarded/disabled.
    expect(document.querySelector("[data-fleet-hub-first-guard]")).not.toBeNull();
    expect(getRowCheckbox("local:server").getAttribute("aria-checked")).toBe("true");
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).toBe("true");
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-checked")).toBe("false");
    expect(getApplyBtn().textContent).toBe("Update 1");

    // Clicking Apply updates ONLY Hub server, NOT Child and NOT runtimes.
    act(() => { getApplyBtn().click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["serverIds"]).toEqual(["local:server"]);
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["runtimeIds"]).toEqual([]);

    // Hub update FAILS -> Child MUST remain blocked.
    await transport.replyAndFlush("fleet_update_apply", {
      openCodexOrderEnforced: false,
      results: [{ id: "local:server", ok: false, status: "failed", error: "Hub restart timed out" }],
    } satisfies FleetUpdateApplyResult, 3);
    expect(document.querySelector("[data-fleet-hub-first-guard]")).not.toBeNull();
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).toBe("true");

    // Retry Hub and succeed -> Child immediately unlocks and can now be applied.
    act(() => {
      document.querySelector<HTMLButtonElement>('[data-fleet-row="local:server"] [data-row-retry]')?.click();
    });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["serverIds"]).toEqual(["local:server"]);
    await transport.replyAndFlush("fleet_update_apply", {
      openCodexOrderEnforced: false,
      results: [{ id: "local:server", ok: true, status: "succeeded", updatedVersion: NEXT }],
    } satisfies FleetUpdateApplyResult, 3);

    expect(document.querySelector("[data-fleet-hub-first-guard]")).toBeNull();
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).not.toBe("true");
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-checked")).toBe("true");
    expect(getApplyBtn().textContent).toBe("Update 1");

    act(() => { getApplyBtn().click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["serverIds"]).toEqual(["server:cc-01"]);
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["runtimeIds"]).toEqual([]);
  });
});
