// @vitest-environment jsdom
// #4750: an update on a machine where threads are working waits (the host says so per row); the person can
// force it, per machine or for every waiting row, after a confirmation that those threads may be interrupted.
// #4751: a row that moves off a renamed package says so.
import { act } from "react";
import { beforeEach, describe, expect, it } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { UpdateEverythingDialog } from "./UpdateEverythingDialog.tsx";
import {
  type DialogFixture, setupDialog, el, flushMicrotasks, type ScriptedTransport,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog({ localeOnOpen: true });
  return dialogFixture.cleanup;
});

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

const settle = () => flushMicrotasks(6);

async function open() {
  setWebLocaleForTest("en");
  const { transport } = dialogFixture.mountWithHost(
    <UpdateEverythingDialog open onOpenChange={() => {}} initialTab="runtimes" />,
  );
  act(() => { transport.reply("fleet_update_check", check); });
  await settle();
  return transport;
}

const click = (selector: string) => act(() => { el(selector).click(); });

async function applyAndWait(transport: ScriptedTransport) {
  click("[data-fleet-update-apply]");
  await settle();
  const first = transport.framesOf("fleet_update_apply").at(-1);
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
    expect(transport.framesOf("fleet_update_apply")).toHaveLength(1);

    // One machine: only its waiting row, forced.
    click('[data-fleet-machine-force="busy-box"]');
    expect(el("[data-fleet-force-confirm]").textContent).toContain("busy-box");
    click("[data-fleet-force-confirm-action]");
    await settle();
    const forced = transport.framesOf("fleet_update_apply").at(-1);
    expect(forced?.["force"]).toBe(true);
    expect(forced?.["runtimeIds"]).toEqual(["busy-box:codex"]);
  });

  it("forces every waiting row at once from the dialog line", async () => {
    const transport = await open();
    await applyAndWait(transport);
    click("[data-fleet-force-all]");
    click("[data-fleet-force-confirm-action]");
    await settle();
    const forced = transport.framesOf("fleet_update_apply").at(-1);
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
