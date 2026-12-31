// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { GoogleWorkspaceMarkFinding, RequestOpened } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { V1I18n } from "../i18n.tsx";
import { WorkspaceTransferSection } from "../settings/connectors/WorkspaceTransferSection.tsx";
import { WorkspaceRefusal } from "./WorkspaceRefusal.tsx";
import "./WorkspaceRefusalNotice.tsx";
import { setRefusedSwitch } from "./workspaceRefusal.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const REVIEW = "/api/connectors/google-workspace-marks/review";
const CONSENT = "/api/connectors/google-ai-transfer/consent";
let findings: GoogleWorkspaceMarkFinding[] = [];
let marks: unknown[] = [];
let calls: { path: string; body: Record<string, unknown> }[] = [];
let close = () => {};
let whileSaving = () => {};
const openThread = vi.fn();
let fingerprint: string | null = null;

beforeEach(() => {
  findings = [];
  marks = [];
  calls = [];
  whileSaving = () => {};
  openThread.mockClear();
  fingerprint = "print-1";
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const path = new URL(String(input), "http://host.test").pathname;
    const reply = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
    if (path === "/api/connectors/google-workspace-marks") return reply(200, { marks });
    if (path === "/api/connectors/snapshot") {
      const plan = fingerprint ? { policy: "commercial_or_api_confirm", planTier: "api" } : { policy: "personal_plan_confirm", planTier: "free" };
      const state = { providerId: "codex", providerInstanceId: "codex", fingerprint, ...plan };
      return reply(200, { connectors: [], googleAiTransfer: state, googleAiTransferPerProvider: { codex: state } });
    }
    const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
    calls.push({ path, body });
    if (path !== REVIEW) {
      whileSaving();
      return reply(200, { updated: true });
    }
    const clear = (body.clear ?? []) as string[];
    const isKept = (finding: GoogleWorkspaceMarkFinding) => finding.basis === "used_here" || finding.basis === "received" || (finding.basis === "unproven" && body.acceptUnproven !== true);
    if (findings.some((finding) => clear.includes(finding.connectorId) && isKept(finding))) return reply(409, { code: "google_workspace_mark_kept", threadId: "t1", findings });
    findings = findings.filter((finding) => !clear.includes(finding.connectorId));
    return reply(200, { threadId: "t1", findings });
  });
});
afterEach(() => {
  close();
  close = () => {};
  setRefusedSwitch("t1", null);
  vi.restoreAllMocks();
});

const q = (selector: string) => document.body.querySelector<HTMLElement>(selector);
async function settle() { for (let i = 0; i < 8; i += 1) await act(async () => { await new Promise((resolve) => setImmediate(resolve)); }); }
async function press(selector: string) {
  const target = q(selector);
  if (!target) throw new Error("missing " + selector);
  await act(async () => target.click());
  await settle();
}
async function show(node: ReactElement) {
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  close = () => { act(() => root.unmount()); client.close(); fake.close(); document.body.replaceChildren(); };
  await act(async () => root.render(
    <HostProvider value={{ client, desktop: true, build: null, now: () => new Date("2026-12-28T00:00:00Z") }}><V1I18n>{node}</V1I18n></HostProvider>,
  ));
  await settle();
  return { fake, client, sent: () => fake.received.filter((frame) => frame.type === "update_settings") };
}
const held = (context: string) => [{ requestId: "resend:r1", runId: "r1", itemId: null, kind: "resend", summary: "The engine could not start. Retry or drop?", context }] as unknown as RequestOpened[];
const engine = { modelSelection: { instanceId: "grok", model: "grok-4.7", options: [{ id: "persistenceMode", value: true }] }, runtimeMode: "approval-required" };
const notice = (openRequests: RequestOpened[] = []) => <WorkspaceRefusal threadId="t1" machine={null} engine={engine} modePending={false} selectedModel={engine.modelSelection} onOpenThread={openThread} openRequests={openRequests} />;

it("leaves full access unchecked until a person turns the check on", async () => {
  const { sent } = await show(<WorkspaceTransferSection />);
  expect(q("[data-workspace-transfer-switch]")?.getAttribute("aria-checked")).toBe("false");
  expect(q("[data-workspace-marks]")).toBeNull();
  await press("[data-workspace-transfer-switch]");
  expect(sent()).toMatchObject([{ enforceWorkspaceTransferInFullAccess: true }]);
  expect(q("[data-workspace-transfer-switch]")?.getAttribute("aria-checked")).toBe("true");
});

it("clears a false mark only after a look, and never offers it for data the chat has", async () => {
  marks = [{ threadId: "t1", title: "Release notes", connectors: ["gmail", "google-drive"] }];
  findings = [{ connectorId: "gmail", basis: "received", sourceTitle: "Mail triage" }, { connectorId: "google-drive", basis: "not_found" }] as GoogleWorkspaceMarkFinding[];
  await show(<WorkspaceTransferSection />);
  expect(q('[data-workspace-mark="t1"]')?.textContent).toContain("Gmail, Google Drive");
  expect(q("[data-workspace-mark-clear]")).toBeNull();
  await press("[data-workspace-mark-check]");
  expect(q("[data-workspace-mark-basis=received]")?.textContent).toContain("Mail triage");
  expect(q("[data-workspace-mark-clear]")?.textContent).toContain("Google Drive");
  expect(q("[data-workspace-mark-clear]")?.textContent).not.toContain("Gmail");
  await press("[data-workspace-mark-clear]");
  expect(calls.map((call) => call.body)).toEqual([{ threadId: "t1" }, { threadId: "t1", clear: ["google-drive"] }]);
  expect(q("[data-workspace-mark-basis=not_found]")).toBeNull();
  expect(q("[data-workspace-mark-clear]")).toBeNull();
});

it("asks for the person's word where the history is gone", async () => {
  marks = [{ threadId: "t1", title: "Old chat", connectors: ["gmail"] }];
  findings = [{ connectorId: "gmail", basis: "unproven" }] as GoogleWorkspaceMarkFinding[];
  await show(<WorkspaceTransferSection />);
  await press("[data-workspace-mark-check]");
  expect(q("[data-workspace-mark-clear]")).toHaveProperty("disabled", true);
  await press("[data-workspace-mark-sure]");
  await press("[data-workspace-mark-clear]");
  expect(calls.at(-1)?.body).toEqual({ threadId: "t1", clear: ["gmail"], acceptUnproven: true });
  expect(q("[data-workspace-mark-cleared]")).not.toBeNull();
});

it("offers consent for the named account and then switches the model again", async () => {
  const again = vi.fn();
  setRefusedSwitch("t1", { refusal: { kind: "consent", connectors: ["gmail", "google-drive"], receiver: "Codex", instanceId: "codex" }, again });
  await show(notice());
  expect(q("[data-workspace-refusal=consent]")?.textContent).toContain("Gmail, Google Drive");
  // The composer area has no [data-v1] of its own: without this one the buttons have no styles.
  expect(q("[data-workspace-refusal]")?.closest("[data-v1][data-composer-lane]")).not.toBeNull();
  await press("[data-workspace-allow]");
  expect(calls).toEqual([]);
  expect(q("[data-app-consent=commercial]")?.textContent).toContain("OpenAI");
  await press("[data-app-primary]");
  expect(calls).toEqual(["gmail", "google-drive"].map((connectorId) => ({ path: CONSENT, body: { connectorId, fingerprint: "print-1", consented: true } })));
  expect(again).toHaveBeenCalledTimes(1);
  expect(q("[data-workspace-refusal]")).toBeNull();
});

it("settles the held send on the current account before a rejected model change", async () => {
  const again = vi.fn();
  setRefusedSwitch("t1", { refusal: { kind: "blocked", connectors: ["gmail"], receiver: "Grok", instanceId: "grok" }, again });
  const current = { ...engine, modelSelection: { instanceId: "codex", model: "gpt-6.3-astra" } };
  const requests = held("This chat holds Google Workspace data (Gmail), and Codex needs your permission to receive it. Allow it, then try again.");
  const deferred = { instanceId: "claudeAgent", model: "claude" };
  await show(<WorkspaceRefusal threadId="t1" machine={null} engine={current} modePending={false} selectedModel={deferred} onOpenThread={openThread} openRequests={requests} />);
  expect(q("[data-workspace-new-chat]")).toHaveProperty("disabled", true);
  await press("[data-workspace-allow]");
  await press("[data-app-primary]");
  expect(calls).toEqual([{ path: CONSENT, body: { connectorId: "gmail", fingerprint: "print-1", consented: true } }]);
  expect(again).not.toHaveBeenCalled();
});

it("does not go back to a model the person has left while the consent was saved", async () => {
  const [first, second] = [vi.fn(), vi.fn()];
  const refusal = { kind: "consent", connectors: ["gmail"], receiver: "Codex", instanceId: "codex" } as const;
  setRefusedSwitch("t1", { refusal, again: first });
  await show(notice());
  await press("[data-workspace-allow]");
  whileSaving = () => setRefusedSwitch("t1", { refusal, again: second });
  await press("[data-app-primary]");
  expect(first).not.toHaveBeenCalled();
  expect(second).not.toHaveBeenCalled();
});

it("offers no consent for an account that cannot have the data", async () => {
  const { fake } = await show(notice(held("This chat holds Google Workspace data (Gmail), and Grok cannot receive it. Choose another AI account for this chat.")));
  expect(q("[data-workspace-refusal=blocked]")?.textContent).toContain("Grok");
  expect(q("[data-workspace-allow]")).toBeNull();
  expect(q("[data-workspace-other-ai]")).toHaveProperty("disabled", true);
  expect(q("[data-workspace-mark-check]")).not.toBeNull();
  await press("[data-workspace-new-chat]");
  expect(fake.received.filter((f) => "clientRequestId" in f)).toEqual([{
    type: "start_thread", kind: "user", reqId: expect.any(String), clientRequestId: expect.any(String),
    modelSelection: { instanceId: "grok", model: "grok-4.7" }, runtimeMode: "approval-required",
  }]);
  expect(openThread).toHaveBeenCalledTimes(1);
  expect(fake.world.threads[openThread.mock.calls[0]![0]]?.lines.map((l) => l.type)).toEqual(["thread.created"]);
  expect(calls).toEqual([]);
});

it("keeps the current model available for a new chat when the requested account lacks an identity", async () => {
  fingerprint = null;
  const again = vi.fn();
  setRefusedSwitch("t1", { refusal: { kind: "consent", connectors: ["gmail"], receiver: "Codex", instanceId: "codex" }, again });
  const { client } = await show(notice());
  expect(q("[data-workspace-allow]")).toBeNull();
  expect(q("[data-workspace-refusal]")?.textContent).toContain("can’t verify this account");
  client.close();
  await press("[data-workspace-new-chat]");
  expect(q("[data-workspace-refusal]")?.textContent).toContain("Not connected");
  expect(openThread).not.toHaveBeenCalled();
  expect(again).not.toHaveBeenCalled();
  expect(calls).toEqual([]);
});

it("opens an empty chat for a legacy hold without inventing consent or dropping the message", async () => {
  await show(notice(held("Allow Google Workspace data for this AI account in Settings > Connectors, then try again.")));
  expect(q("[data-workspace-allow]")).toBeNull();
  await press("[data-workspace-new-chat]");
  expect(openThread).toHaveBeenCalledTimes(1);
  expect(calls).toEqual([]);
});

it("starts once and does not navigate after the refusal is gone", async () => {
  setRefusedSwitch("t1", { refusal: { kind: "blocked", connectors: ["gmail"], receiver: "Cursor", instanceId: "cursor" }, again: vi.fn() });
  const { fake } = await show(notice());
  const button = q("[data-workspace-new-chat]")!;
  await act(async () => {
    button.click();
    button.click();
    flushSync(() => setRefusedSwitch("t1", null));
  });
  await settle();
  expect(fake.received.filter((f) => f.type === "start_thread")).toHaveLength(1);
  expect(openThread).not.toHaveBeenCalled();
});

it("does not default an unknown access mode to full access or open a local recovery for remote data", async () => {
  const context = held("This AI account cannot receive Google Workspace data. Choose another provider for this chat.");
  await show(<>
    <WorkspaceRefusal threadId="t1" machine={null} engine={{ ...engine, runtimeMode: "future" }} modePending={false} selectedModel={engine.modelSelection} onOpenThread={openThread} openRequests={context} />
    <WorkspaceRefusal threadId="t2" machine={{ nodeId: "remote", name: "Other" }} engine={engine} modePending={false} selectedModel={engine.modelSelection} onOpenThread={openThread} openRequests={context} />
  </>);
  expect(document.querySelectorAll("[data-workspace-new-chat]")).toHaveLength(1);
  expect(q("[data-workspace-new-chat]")).toHaveProperty("disabled", true);
});

it("says nothing about an engine that really failed", async () => {
  await show(notice(held("spawn failed")));
  expect(q("[data-workspace-refusal]")).toBeNull();
});
