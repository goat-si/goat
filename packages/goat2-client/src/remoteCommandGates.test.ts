// Remote command gates (Part 3 Wave 6A): the refusals the web host client gave before sending, in the same order.
import { describe, expect, it } from "vitest";
import type { CommandError, MachineRef } from "@goat2/contracts-rs";
import { remoteCommandCapabilityBlock, type RemoteCommandGateErrors, type RemoteCommandGateFlags } from "./remoteCommandGates.ts";

const machine: MachineRef = { nodeId: "n1", name: "Studio" };
const none: RemoteCommandGateFlags = {
  remotePanels: false, remoteSettings: false, remoteStorageSupported: null, remoteProviderSetup: false, remoteProviderFlowsSupported: null,
  remoteMcpEdit: false, remoteSourceControl: false, remoteComputerUse: false, remoteDevices: false, remoteSecrets: false,
  remoteMemory: false, remoteFleetRouting: false, cloudAgents: false, remoteBots: false, remoteRoutines: false, remoteSkillsMcp: false,
  multiAccountSettingsSupported: null,
};
const all: RemoteCommandGateFlags = Object.fromEntries(Object.keys(none).map((key) => [key, true])) as unknown as RemoteCommandGateFlags;
const refusal = (reason: string) => (m: MachineRef): CommandError => ({ code: "failed_precondition", reason, message: m.nodeId, retryable: false });
const errors: RemoteCommandGateErrors = { settingsOutdated: refusal("settings"), providerFlowsOutdated: refusal("flows"), storageOutdated: refusal("storage") };
const block = (body: Record<string, unknown>, flags = none) => remoteCommandCapabilityBlock(body as { type: string }, flags, errors);

describe("remoteCommandCapabilityBlock", () => {
  it("lets every command through without a machine or on a host that forwards it", () => {
    for (const type of ["git_status", "update_settings", "list_secrets", "provider_auth_start", "run_storage_cleanup"]) {
      expect(block({ type })).toBeNull();
      expect(block({ type, machine }, all)).toBeNull();
    }
  });

  it("refuses a remote panel command on a host without remotePanels, with its own message", () => {
    expect(block({ type: "git_status", machine })).toMatchObject({ code: "unavailable", reason: "remote_outdated", message: expect.stringContaining("Studio") });
    expect(block({ type: "list_refs", threadId: "t", machine })?.code).toBe("unavailable");
    expect(block({ type: "list_refs", machine })).toBeNull();
  });

  it("reads forge_providers without a thread as Settings > Source Control", () => {
    expect(block({ type: "forge_providers", machine })?.reason).toBe("settings");
    expect(block({ type: "forge_providers", machine }, { ...none, remoteSourceControl: true })).toBeNull();
    expect(block({ type: "forge_providers", threadId: "t", machine })?.code).toBe("unavailable");
  });

  it("gates each Settings page on its own flag", () => {
    const cases: Array<[string, keyof RemoteCommandGateFlags, string]> = [
      ["provider_install_start", "remoteProviderSetup", "settings"],
      ["upsert_mcp_server", "remoteMcpEdit", "settings"],
      ["revoke_computer_use_app", "remoteComputerUse", "settings"],
      ["device_settings", "remoteDevices", "settings"],
      ["rotate_secret", "remoteSecrets", "settings"],
      ["memory_search", "remoteMemory", "settings"],
      ["fleet_routing", "remoteFleetRouting", "settings"],
      ["cloud_agent", "cloudAgents", "settings"],
      ["bot_channel", "remoteBots", "settings"],
      ["reset_bot_memory", "remoteBots", "settings"],
      ["slack_channel", "remoteBots", "settings"],
      ["list_scheduled_tasks", "remoteRoutines", "settings"],
      ["update_scheduled_task", "remoteRoutines", "settings"],
      ["run_scheduled_task", "remoteRoutines", "settings"],
      ["test_gate_script", "remoteRoutines", "settings"],
      ["remove_mcp_server", "remoteSkillsMcp", "settings"],
      ["subscribe_storage_cleanup", "remoteStorageSupported", "storage"],
      ["search_acp_registry", "remoteProviderFlowsSupported", "flows"],
      ["refresh_providers", "remoteSettings", "settings"],
      ["patch_provider_accounts", "multiAccountSettingsSupported", "settings"],
    ];
    for (const [type, flag, reason] of cases) {
      expect(block({ type, machine })?.reason, type).toBe(reason);
      expect(block({ type, machine }, { ...none, [flag]: true }), type).toBeNull();
    }
  });

  it("does not send an account edit to another machine through a host that only has remoteSettings", () => {
    for (const multiAccountSettingsSupported of [null, false]) {
      expect(block({ type: "patch_provider_accounts", machine }, { ...none, remoteSettings: true, multiAccountSettingsSupported })?.reason).toBe("settings");
    }
  });

  it("leaves a thread-scoped skills rescan and the memory receipt to the thread paths", () => {
    expect(block({ type: "rescan_global_skills", threadId: "t", machine })).toBeNull();
    expect(block({ type: "memory_turn_receipt", threadId: "t", machine })).toBeNull();
  });
});
