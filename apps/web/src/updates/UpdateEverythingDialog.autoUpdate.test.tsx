// @vitest-environment jsdom
// What a person sees of automatic updates in the Update dialog: this machine's switches, and each
// machine's last automatic-update result under its name.
import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { DEFAULT_HOST_SETTINGS } from "../generalSettingsHost.ts";
import { SettingsScopeProvider } from "../settings/settingsScope.tsx";
import { AutoUpdateDesktopSync } from "./AutoUpdateDesktopSync.tsx";
import { UpdateEverythingDialog } from "./UpdateEverythingDialog.tsx";
import {
  type DialogFixture, setupDialog, runtime, settle, upToDate,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog();
  return dialogFixture.cleanup;
});

const check = (autoUpdate: unknown[]) => ({
  checkedAt: "2026-12-04T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [],
  runtimes: [runtime("local", "local", "This Mac", "codex", upToDate()), runtime("dev-cc01", "goat2-cc-01", "cc-01", "agy", upToDate())],
  autoUpdate,
});
const updatedHere = {
  host: "local",
  state: { runtimes: true, servers: true, outcome: "updated", detail: "Codex 0.172.0 → 0.174.0", at: "2026-12-04T11:40:00.000Z" },
};
const failedThere = {
  host: "goat2-cc-01",
  state: { runtimes: true, servers: true, followsHome: "This Mac", outcome: "failed", detail: "Antigravity: npm ERR! network", at: "2026-12-04T11:41:00.000Z", nextAttemptAt: "2026-12-04T11:51:00.000Z" },
};

function configureRemote(client: HostClient, selectedMachineId: string | null) {
  if (selectedMachineId) {
    vi.spyOn(client, "hasRemoteSettingsCapability").mockReturnValue(true);
    vi.spyOn(client, "watchRemoteSettingsCapability").mockImplementation((cb) => { cb(true); return () => {}; });
    vi.spyOn(client, "watchFleet").mockImplementation((cb) => {
      cb({ snapshot: {
        generatedAt: "2026-12-12T00:00:00Z", localNodeId: "local-node",
        summary: { total: 2, online: 2, offline: 0, running: 0, needsYou: 0, alerts: 0 },
        machines: ["local-node", selectedMachineId].map((nodeId, index) => ({
          status: { machine: { nodeId, name: nodeId }, state: "online", isLocal: index === 0 },
          work: { runningCount: 0, needsYouCount: 0, agents: [] }, alerts: [],
        })), relay: null,
      } as never, unavailable: null });
      return () => {};
    });
  }
}

async function openWith(value: unknown, settings: unknown = DEFAULT_HOST_SETTINGS, selectedMachineId: string | null = null) {
  const { transport } = dialogFixture.mountWithHost(
    <SettingsScopeProvider pathname="/settings/general" selectedMachineId={selectedMachineId} onSelectMachine={() => {}}>
      <UpdateEverythingDialog open onOpenChange={() => {}} initialTab="runtimes" />
    </SettingsScopeProvider>,
    { configure: (client) => configureRemote(client, selectedMachineId) },
  );
  act(() => { transport.reply("fleet_update_check", value); });
  await settle(2);
  act(() => { transport.replySettings(settings); });
  await settle(1);
  return transport;
}

// Every runtime here is up to date: a machine whose automatic update failed is listed with the failure on
// its closed line; any other machine is named in the "up to date" list with its last result.
const header = (host: string) =>
  (document.querySelector('[data-fleet-machine="' + host + '"] [data-fleet-machine-header]') ??
    document.querySelector('[data-fleet-up-to-date-machine="' + host + '"]'))?.textContent ?? "";
const runtimesSwitch = () => {
  const el = document.querySelector<HTMLElement>("[data-fleet-auto-runtimes]");
  if (!el) throw new Error("expected the runtimes switch");
  return el;
};

function installPolicyBridge() {
  const desktopState = { enabled: true, status: "idle", channel: "nightly", installPolicy: "restart-when-idle" };
  const setInstallPolicy = vi.fn(async (policy: string) => ({ ...desktopState, installPolicy: policy }));
  dialogFixture.installDesktop({ getUpdateState: async () => desktopState, setInstallPolicy });
  return setInstallPolicy;
}

describe("Automatic updates in the Update dialog", () => {
  it("shows each machine's last automatic-update result under its name", async () => {
    await openWith(check([updatedHere, failedThere]));

    expect(header("local")).toContain("Updated automatically at");
    expect(header("local")).toContain("Codex 0.172.0 → 0.174.0");
    expect(header("goat2-cc-01")).toContain("Automatic update failed: Antigravity: npm ERR! network");
    expect(header("goat2-cc-01")).toContain("retry at");
    expect(document.querySelector('[data-fleet-machine="goat2-cc-01"] [data-fleet-machine-header] [data-fleet-auto-update="failed"]')).not.toBeNull();
    expect(document.querySelector('[data-fleet-up-to-date-machine="local"]')).not.toBeNull();
  });

  it("turns this machine's automatic runtime updates off with one switch", async () => {
    const transport = await openWith(check([updatedHere]));

    expect(document.querySelector("[data-fleet-auto-update-settings]")?.textContent).toContain("Automatic updates on this machine");
    expect(runtimesSwitch().getAttribute("aria-checked")).toBe("true");
    expect(runtimesSwitch().hasAttribute("data-disabled")).toBe(false);
    act(() => { runtimesSwitch().click(); });

    const sent = transport.last("update_settings");
    expect(sent?.["automaticRuntimeUpdates"]).toBe(false);
    expect(sent?.["automaticServerUpdates"]).toBeUndefined();
  });

  it("uses the local settings feed even when a different machine is selected", async () => {
    const transport = await openWith(check([updatedHere]), DEFAULT_HOST_SETTINGS, "remote-node");
    expect(runtimesSwitch().getAttribute("aria-checked")).toBe("true");
    expect(runtimesSwitch().hasAttribute("data-disabled")).toBe(false);
    act(() => { runtimesSwitch().click(); });
    expect(transport.last("update_settings")?.["automaticRuntimeUpdates"]).toBe(false);
  });

  it("shows a Child's runtime switch as its Home's, read-only, and keeps its server switch its own", async () => {
    const transport = await openWith(check([{
      host: "local",
      state: { runtimes: false, servers: true, followsHome: "mac-studio", outcome: "off", detail: "Automatic runtime updates are off (following mac-studio)" },
    }]));

    expect(document.querySelector("[data-fleet-auto-update-settings]")?.textContent).toContain(
      "This machine follows mac-studio, its OpenCodex Home, for runtime updates.");
    expect(runtimesSwitch().getAttribute("aria-checked")).toBe("false");
    expect(runtimesSwitch().hasAttribute("data-disabled")).toBe(true);
    expect(header("local")).toContain("Automatic runtime updates are off (following mac-studio)");

    const serverSwitch = document.querySelector<HTMLElement>("[data-fleet-auto-servers]");
    expect(serverSwitch?.getAttribute("aria-checked")).toBe("true");
    expect(serverSwitch?.hasAttribute("data-disabled")).toBe(false);
    act(() => { serverSwitch?.click(); });
    expect(transport.last("update_settings")?.["automaticServerUpdates"]).toBe(false);
  });

  it("stops running threads for an update only after the person chose a time, and says what that does", async () => {
    const trigger = () => document.querySelector<HTMLElement>("[data-fleet-auto-window]");
    const hint = () => document.querySelector("[data-fleet-auto-window-hint]")?.textContent ?? null;
    const transport = await openWith(check([updatedHere]));
    expect(trigger()?.textContent).toContain("Wait until they finish");
    expect(hint()).toBeNull();
    await act(async () => { trigger()?.click(); await Promise.resolve(); });
    const four = [...document.querySelectorAll<HTMLElement>('[data-slot="select-item"]')].find((el) => el.textContent?.startsWith("Stop them from 04:00 AM"));
    expect(four?.textContent).toBe("Stop them from 04:00 AM to 05:00 AM");
    await act(async () => { four?.click(); await Promise.resolve(); });
    expect(transport.last("update_settings")?.["automaticUpdateWindow"]).toEqual({ startMinute: 240, endMinute: 300 });

    // One that is no full hour, set in the settings file, shows as it is.
    act(() => { transport.replySettings({ ...DEFAULT_HOST_SETTINGS, automaticUpdateWindow: { startMinute: 1410, endMinute: 30 } }); });
    expect(trigger()?.textContent).toContain("Stop them from 11:30 PM to 12:30 AM");
    expect(hint()).toContain("They do not continue by themselves");
  });

  it("has nothing to choose while automatic updates are off", async () => {
    await openWith(check([updatedHere]), { ...DEFAULT_HOST_SETTINGS, automaticServerUpdates: false, automaticRuntimeUpdates: false });
    expect(document.querySelector("[data-fleet-auto-window]")?.hasAttribute("data-disabled")).toBe(true);
  });

  it("on the desktop app, turning the app & server switch off also pauses the app's own installs", async () => {
    const setInstallPolicy = installPolicyBridge();
    const transport = await openWith(check([updatedHere]));
    await settle(1);

    const serverSwitch = document.querySelector<HTMLElement>("[data-fleet-auto-servers]");
    expect(document.querySelector("[data-fleet-auto-update-settings]")?.textContent).toContain("GOAT 2 app & server");
    expect(serverSwitch?.getAttribute("aria-checked")).toBe("true");
    act(() => { serverSwitch?.click(); });

    expect(transport.last("update_settings")?.["automaticServerUpdates"]).toBe(false);
    expect(setInstallPolicy).toHaveBeenCalledWith("paused");
  });

  it("pauses the desktop app's installs whenever the host switch is off, with no dialog open", async () => {
    const setInstallPolicy = installPolicyBridge();
    const { transport } = dialogFixture.mountWithHost(<AutoUpdateDesktopSync />, { desktop: true });
    await settle(1);
    // Turned off from somewhere else (goat2 settings, another client).
    act(() => { transport.replySettings({ ...DEFAULT_HOST_SETTINGS, automaticServerUpdates: false }); });
    await settle(2);

    expect(setInstallPolicy).toHaveBeenCalledWith("paused");
  });
});
