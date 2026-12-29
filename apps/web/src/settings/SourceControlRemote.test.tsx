// @vitest-environment jsdom
// Settings > Source Control on another machine of the fleet: with host_status.remoteSourceControl the page checks
// that machine's git and forge CLIs and runs its GitHub App device sign-in there (its host keeps the token; the user
// code and verification URL show here). An older home host keeps the "runs directly on" notice and sends nothing.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { SETTINGS_SOURCE_CONTROL_PATH } from "./SettingsMode.tsx";
import { DEFAULT_HOST_SETTINGS } from "./scopedHostSettings.ts";
import { SettingsScopeProvider } from "./settingsScope.tsx";
import { SourceControlSettingsMain } from "./SourceControlSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
const FLEET: FleetSnapshot = {
  machines: [
    { status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
    { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-08T00:00:00.000Z" }, cached: false },
  ],
};
const B_PROVIDERS = [
  {
    kind: "github", label: "GitHub", executable: "gh", status: "available", version: "2.60.0",
    auth: { status: "authenticated", account: "b-user", host: "github.com" },
  },
];
const signedOut = { host: "github.com", state: "signedOut" };
const pending = {
  host: "github.com", state: "pending",
  prompt: { userCode: "WDJB-MJHT", verificationUri: "https://github.com/login/device", expiresAt: 4_102_444_800_000 },
};

const flush = async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); };

function makeHost(remoteSourceControl: boolean) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
  const ok = (reqId: string, value: Record<string, unknown>) =>
    queueMicrotask(() => emit({ type: "command_result", reqId, ok: true, value } as unknown as HostFrame));
  const transport: Transport = {
    state: "open",
    onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
    onState(cb) { stateCbs.add(cb); return () => stateCbs.delete(cb); },
    close() { for (const cb of stateCbs) cb("closed"); },
    send(frame: ClientFrame) {
      sent.push(frame);
      if (frame.type === "subscribe_host_status") {
        queueMicrotask(() => emit({
          type: "host_status", subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: true,
          ...(remoteSourceControl ? { remoteSourceControl: true } : {}),
        } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_fleet_summary") {
        queueMicrotask(() => emit({ type: "error", subId: frame.subId, code: "unknown_frame", message: "unknown variant `subscribe_fleet_summary`" } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_fleet") {
        queueMicrotask(() => emit({ type: "fleet", subId: frame.subId, snapshot: FLEET }));
        return;
      }
      if (frame.type === "subscribe_settings") {
        const remote = "machine" in frame && frame.machine;
        queueMicrotask(() => emit({
          type: "settings", subId: frame.subId, settings: DEFAULT_HOST_SETTINGS, externalMcpInjectionEnabled: true,
          ...(remote ? { machine: MAC_B } : {}),
        } as unknown as HostFrame));
        return;
      }
      const reqId = (frame as { reqId?: string }).reqId;
      if (!reqId) return;
      if (frame.type === "forge_providers") ok(reqId, { forgeProviders: B_PROVIDERS });
      if (frame.type === "forge_github_app") {
        const action = (frame as { action: string }).action;
        ok(reqId, { forgeGithubApp: { configured: true, appName: "GOAT for GitHub", hosts: [action === "start" ? pending : signedOut] } });
      }
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { client, transport, sent };
}

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => { for (const end of mounted.splice(0)) await end(); });

async function mount(client: HostClient, transport: Transport) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => transport.send(f), transport, rawTransport: transport },
      children: createElement(SettingsScopeProvider, {
        pathname: SETTINGS_SOURCE_CONTROL_PATH, selectedMachineId: MAC_B.nodeId, onSelectMachine: () => {},
        children: createElement(SourceControlSettingsMain),
      }),
    } as never));
    await flush();
  });
  await act(async () => { await flush(); });
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); client.close(); });
  return container;
}

describe("Settings > Source Control on another machine", () => {
  it("checks Mac B's CLIs and runs Mac B's GitHub App sign-in from this window", async () => {
    const { client, transport, sent } = makeHost(true);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-forge-providers-remote-only]")).toBeNull();
    expect(container.querySelector("[data-github-app-remote-only]")).toBeNull();
    // Before the fleet answers the page reads this machine; once Mac B is the scope it asks Mac B.
    const forMacB = (type: string) =>
      sent.filter((f) => f.type === type && (f as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId);
    const probe = forMacB("forge_providers").at(-1) as Record<string, unknown> | undefined;
    expect(probe).toMatchObject({ machine: MAC_B });
    expect(probe && "threadId" in probe).toBe(false);
    expect(probe && "cwd" in probe).toBe(false);
    expect(container.textContent).toContain("b-user");
    expect(forMacB("forge_github_app")[0]).toMatchObject({ action: "status", machine: MAC_B });

    const signIn = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.trim() === "Sign in");
    expect(signIn).toBeTruthy();
    await act(async () => { signIn!.click(); await flush(); });
    expect(forMacB("forge_github_app").at(-1)).toMatchObject({ action: "start", host: "github.com", machine: MAC_B });
    expect(container.querySelector("[data-github-app-code]")?.textContent).toBe("WDJB-MJHT");
  });

  it("an older home host keeps the notice for Mac B and sends nothing for it", async () => {
    const { client, transport, sent } = makeHost(false);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-forge-providers-remote-only]")).not.toBeNull();
    expect(container.querySelector("[data-github-app-remote-only]")).not.toBeNull();
    const named = () =>
      sent.filter((f) => (f.type === "forge_providers" || f.type === "forge_github_app") && (f as { machine?: MachineRef }).machine);
    expect(named()).toHaveLength(0);
    const direct = await client.forgeGithubApp("status", undefined, undefined, MAC_B);
    expect(direct.ok).toBe(false);
    expect(direct.error?.reason).toBe("remote_outdated");
    expect(named()).toHaveLength(0);
  });
});
