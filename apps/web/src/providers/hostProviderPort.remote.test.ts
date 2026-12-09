// A provider port bound to another machine (Settings > Providers with a remote machine chosen): install, reinstall,
// cancel and sign-out run on that machine over Pen 2; sign-in and registry flows run there too (ui_remote_panels.provider_flows/1).
import { describe, expect, it } from "vitest";
import type { CommandValue, MachineRef, ProviderAuthState } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { ProviderFeedState } from "@goat2/client";
import type { CommandResult } from "../host/wire.ts";
import { hostProviderPort } from "./hostProviderPort.ts";

const MACHINE: MachineRef = { nodeId: "dev-b", name: "Studio" };

type Sent = { body: Record<string, unknown>; clientRequestId: string };

function remoteClient(answers: CommandResult[]) {
  const sent: Sent[] = [];
  const client = {
    watchMachineProviders: (_m: MachineRef, _cb: unknown) => () => {},
    onMachineProvidersRefused: (_m: MachineRef, _cb: unknown) => () => {},
    watchMachineProviderState: (_m: MachineRef, _cb: (s: ProviderFeedState) => void) => () => {},
    providerCommand: (body: Record<string, unknown>, clientRequestId: string) => {
      sent.push({ body, clientRequestId });
      return Promise.resolve(answers.shift() ?? { ok: true, value: {} });
    },
  } as unknown as HostClient;
  return { port: hostProviderPort(client, MACHINE), sent };
}

const installing = { driver: "codex", operationId: "op-1", phase: "downloading", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: null };

describe("hostProviderPort on another machine", () => {
  it("install, cancel and sign-out go to that machine and resolve with its states", async () => {
    const { port, sent } = remoteClient([
      { ok: true, value: { installState: installing } } as CommandResult,
      { ok: true, value: { installState: { ...installing, phase: "idle", operationId: null } } } as CommandResult,
      { ok: true, value: { authState: { instanceId: "codex", phase: "idle", flowId: null, authorizationUrl: null, expiresAt: null, message: null } } } as CommandResult,
    ]);
    await expect(port.call("providerInstall.start", { instanceId: "codex" })).resolves.toMatchObject({ phase: "downloading", operationId: "op-1" });
    await expect(port.call("providerInstall.cancel", { instanceId: "codex", operationId: "op-1" })).resolves.toMatchObject({ phase: "idle" });
    await expect(port.call("providerAuth.logout", { instanceId: "codex" })).resolves.toMatchObject({ phase: "idle" });
    expect(sent.map((s) => s.body)).toEqual([
      { type: "provider_install_start", instanceId: "codex", machine: MACHINE },
      { type: "provider_install_cancel", instanceId: "codex", operationId: "op-1", machine: MACHINE },
      { type: "provider_auth_logout", instanceId: "codex", machine: MACHINE },
    ]);
  });

  it("a dropped link after the install left asks once more with the same key, never a new install", async () => {
    const { port, sent } = remoteClient([
      { ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "may have applied", retryable: true } } as CommandResult,
      { ok: true, value: { installState: installing } } as CommandResult,
    ]);
    await expect(port.call("providerInstall.start", { instanceId: "codex" })).resolves.toMatchObject({ operationId: "op-1" });
    expect(sent).toHaveLength(2);
    expect(sent[1]!.clientRequestId).toBe(sent[0]!.clientRequestId);
  });

  it("sign-in and registry flows go to that machine too (ui_remote_panels.provider_flows/1)", async () => {
    const waiting: ProviderAuthState = { instanceId: "codex", phase: "waiting", flowId: "f-1", authorizationUrl: "https://auth.example.invalid/device", expiresAt: null, message: null };
    const answer = (reqId: string, value: CommandValue): CommandResult => ({ type: "command_result", reqId, ok: true, value });
    const { port, sent } = remoteClient([
      answer("r-auth", { authState: waiting }),
      answer("r-search", { registrySearch: { agents: [] } }),
    ]);
    await expect(port.call("providerAuth.start", { instanceId: "codex" })).resolves.toMatchObject({ phase: "waiting", flowId: "f-1" });
    await expect(port.call("server.searchAcpRegistry", { query: "ki" })).resolves.toEqual({ agents: [] });
    expect(sent.map((s) => s.body)).toEqual([
      { type: "provider_auth_start", instanceId: "codex", machine: MACHINE },
      { type: "search_acp_registry", query: "ki", machine: MACHINE },
    ]);
  });
});
