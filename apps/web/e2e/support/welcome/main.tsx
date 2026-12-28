// Acceptance-only entry: the production App and HostProvider with an isolated in-memory host.
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { initializeAppearance, V1I18n } from "../../../src/surfaces.ts";
import "../../../src/app.css";
import "../../../src/index.css";
import "../../../src/lift-entry.css";
import { App } from "../../../src/App.tsx";
import { HostProvider } from "../../../src/host/HostProvider.tsx";
import { FakeHost } from "../../../src/host/fakeHost.ts";
import { FakeProviders, demoProviderEntries } from "../../../src/host/fakeProviders.ts";
import { demoWorld } from "../../../src/host/demoWorld.ts";
import { HostClient } from "../../../src/host/client.ts";
import { memoryStorage } from "../../../src/host/outbox.ts";
import type { Transport } from "../../../src/host/transport.ts";
import type { HostFrame } from "../../../src/host/wire.ts";
import { UiStore } from "../../../src/ui-state/uiState.ts";

const world = demoWorld();
// Missing Antigravity ACP runtime, as returned by probe_antigravity.rs (cli is absent for this driver).
const entries = demoProviderEntries("2026-01-01T00:00:00Z").filter(e => ["codex", "claudeAgent", "antigravity", "opencode"].includes(e.instanceId)).map(e => {
  if (e.instanceId !== "antigravity") return e;
  const { cli: _cli, binaryPath: _binaryPath, ...probe } = e.probe;
  return { ...e, setup: { canAuthenticate: true, canInstall: false }, probe: { ...probe, installed: false, version: null, status: "error" as const, auth: { status: "unknown" as const }, models: [], message: "Antigravity ACP runtime is not installed. Install it in this environment's provider settings or set a custom ACP executable path. The Antigravity app, IDE, and CLI are separate installations." } };
});
const params = new URLSearchParams(location.search);
// ?providers=<name>: one account of each named provider, in states a real host reports (welcomeSetupStep).
type Entry = (typeof entries)[number];
const inState = (instanceId: string, probe: Partial<Entry["probe"]>, extra: Partial<Entry> = {}): Entry => {
  const base = entries.find((e) => e.instanceId === instanceId);
  if (!base) throw new Error("no " + instanceId);
  return { ...base, setup: { canAuthenticate: true, canInstall: true }, ...extra, probe: { ...base.probe, version: "1.2.0", installed: true, cli: "ok" as never, ...probe } };
};
const unknown = { status: "unknown" as const };
const PROVIDER_SCENES: Readonly<Record<string, Entry[]>> = {
  unconfirmed: [
    inState("codex", { status: "ready", auth: unknown }),
    inState("claudeAgent", { status: "disabled", version: null, models: [], auth: unknown }, { enabled: false }),
    inState("antigravity", { status: "warning", models: [], auth: unknown, message: "Antigravity is installed. Account access is not checked yet." }),
  ],
  broken: [
    inState("codex", { status: "error", auth: unknown, message: "codex exited with code 1 before it answered." }),
    inState("claudeAgent", { status: "ready", auth: { status: "unauthenticated" } }, { setup: { canAuthenticate: false, canInstall: false } }),
    inState("antigravity", { status: "error", version: null, cli: undefined as never, binaryPath: undefined as never, models: [], auth: unknown, message: "The check took too long." }),
  ],
};
world.providers = new FakeProviders(PROVIDER_SCENES[params.get("providers") ?? ""] ?? entries, undefined, { stepMs: 30_000 });
const fake = new FakeHost(world);
fake.serveMachineIdentity({ ownerName: "Alex", machineName: "test-computer", account: "anonymous", tailscale: params.has("offline") ? "stopped" : "running", machines: params.has("joined") ? 2 : 1, needsConfirmation: !params.has("legacy") });
fake.serveSshConnect([{ target: "test-laptop", source: "ssh_config" }], { "test-laptop": { nodeId: "test-laptop-node", name: "test-laptop" } });
fake.enableMemoryScene("memory");
const listeners = new Set<(frame: HostFrame) => void>();
const fixtureCommands: string[] = [];
(window as Window & { __welcomeFake?: FakeHost }).__welcomeFake = fake;
(window as Window & { __welcomeCommands?: string[] }).__welcomeCommands = fixtureCommands;
const pendingBotUpdates = new Set<unknown>();
fake.onFrame(frame => {
  const f = frame as unknown as Record<string, unknown>;
  if (f.type === "command_result" && f.ok === true && pendingBotUpdates.delete(f.reqId)) {
    const settings = JSON.parse(sessionStorage.getItem("welcome-test-settings") ?? '{}');
    settings.mainBotModelChosenByPerson = true;
    sessionStorage.setItem("welcome-test-settings", JSON.stringify(settings));
  }
  for (const listener of listeners) listener(frame);
});
const transport: Transport = {
  get state() { return fake.state; },
  onState: cb => fake.onState(cb),
  onFrame: cb => { listeners.add(cb); return () => { listeners.delete(cb); }; },
  close: () => fake.close(),
  send(frame) {
    const f = frame as unknown as Record<string, unknown>;
    if (typeof f.type === "string") fixtureCommands.push(f.type);
    if (params.has("old-pen") && (f.type === "identity_set" || (!params.has("new-settings") && (f.type === "client_settings_get" || f.type === "client_settings_update")))) {
      const error = f.type === "identity_set" ? { code: "not_available", reason: "not_available", message: "This machine's Pen is too old to keep an owner name. Update GOAT and try again.", retryable: false } : { code: "unknown_frame", reason: "unsupported", message: "Unsupported by this host", retryable: false };
      queueMicrotask(() => { for (const listener of listeners) listener({ type: "command_result", reqId: f.reqId, ok: false, error } as HostFrame); });
      return;
    }
    if (f.type === "client_settings_get" || f.type === "client_settings_update") {
      const settings = JSON.parse(sessionStorage.getItem("welcome-test-settings") ?? '{"mainBotModelChosenByPerson":false}');
      if (f.type === "client_settings_update") {
        const patch = f.patch as Record<string, unknown> | undefined;
        if (!patch || f.onboardingCompletedAt !== undefined || f.defaultModelSelection !== undefined) {
          queueMicrotask(() => { for (const listener of listeners) listener({ type: "command_result", reqId: f.reqId, ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "Expected nested client settings patch", retryable: false } } as HostFrame); });
          return;
        }
        if (patch.onboardingCompletedAt !== undefined) settings.onboardingCompletedAt = patch.onboardingCompletedAt;
        if (patch.onboardingStartedAt !== undefined) settings.onboardingStartedAt = patch.onboardingStartedAt;
        if (patch.defaultModelSelection !== undefined) settings.defaultModelSelection = patch.defaultModelSelection;
        sessionStorage.setItem("welcome-test-settings", JSON.stringify(settings));
      }
      queueMicrotask(() => { for (const listener of listeners) listener({ type: "command_result", reqId: f.reqId, ok: true, value: settings } as HostFrame); });
    } else {
      if (f.type === "update_bot" && f.defaultModelSelection) pendingBotUpdates.add(f.reqId);
      fake.send(frame);
    }
  },
};
const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
initializeAppearance();
const root = document.getElementById("root");
if (!root) throw new Error("Welcome acceptance fixture root is missing");
createRoot(root).render(<StrictMode><HostProvider value={{ client, rawTransport: transport, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={new UiStore({}, null)} scene={null} /></V1I18n></HostProvider></StrictMode>);
