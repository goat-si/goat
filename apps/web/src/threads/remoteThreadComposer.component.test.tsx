// @vitest-environment jsdom
// What a person sees in the composer of a thread that runs on another machine (owner report 2026-12-04): the model chip
// shows that machine's model and tier (never this machine's catalog) and is read-only with the reason; the attach button
// says why it cannot attach instead of failing an upload this host cannot take.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { resetNewThreadWorkspace } from "@v1/surfaces";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: { data: readonly unknown[]; renderItem: (info: { item: unknown; index: number }) => React.ReactNode }) => (
    <div>{props.data.map((item, index) => <div key={index}>{props.renderItem({ item, index })}</div>)}</div>
  ),
}));
const toastAdd = vi.hoisted(() => vi.fn(() => "toast-1"));
vi.mock("../v1/components/ui/toast.tsx", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown> & { toastManager: object }>();
  return { ...actual, toastManager: { ...actual.toastManager, add: toastAdd } };
});
import { ThreadColumn } from "./ThreadMode.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry, ServerProviderModel } from "../providers/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MODEL = "anthropic/claude-opus-5-5";
const MACHINE = { nodeId: "mbp-hub", name: "jun's MacBook Pro" };
const reasoning = { type: "select" as const, id: "reasoningEffort", label: "Reasoning", currentValue: "medium",
  options: [{ id: "low", label: "Low" }, { id: "medium", label: "Medium", isDefault: true }, { id: "high", label: "High" }, { id: "xhigh", label: "Extra High" }] };
/** This Mac's Codex lists the model with a Fast default tier (its config says service_tier = "fast"). */
const localModel: ServerProviderModel = { slug: MODEL, name: MODEL, isCustom: false, capabilities: { optionDescriptors: [reasoning,
  { type: "select", id: "serviceTier", label: "Service Tier", currentValue: "fast", options: [{ id: "default", label: "Standard" }, { id: "fast", label: "Fast", isDefault: true }] }] } };
/** The thread's machine lists it with reasoning steps only, as opencodex reports it (no speed tiers). */
const remoteModel: ServerProviderModel = { slug: MODEL, name: MODEL, isCustom: false, capabilities: { optionDescriptors: [reasoning] } };
const withCodexModel = (m: ServerProviderModel): ServerProviderEntry[] => demoProviderEntries("2026-12-04T00:00:00Z")
  .map((e) => e.instanceId === "codex" ? { ...e, probe: { ...e.probe, models: [m] } } : e);

const origRAF = globalThis.requestAnimationFrame;
const origRO = globalThis.ResizeObserver;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
const origMatchMedia = window.matchMedia;
beforeEach(() => {
  window.localStorage.clear();
  resetNewThreadWorkspace();
  window.matchMedia = vi.fn((query: string) => ({ matches: false, media: query, onchange: null, addEventListener: vi.fn(), removeEventListener: vi.fn(), addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn(() => false) })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => { cb(0); return 1; }) as typeof requestAnimationFrame;
  if (typeof globalThis.ResizeObserver === "undefined") globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
  HTMLElement.prototype.scrollIntoView = vi.fn();
});
let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  resetNewThreadWorkspace();
  toastAdd.mockClear();
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.ResizeObserver = origRO;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
});

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() {}
}

function remoteCard(): ThreadCard {
  return {
    id: "t-remote", kind: "user", title: "Remote thread", projectId: null, botId: null, parent: null, machine: MACHINE,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: MODEL, options: [{ id: "reasoningEffort", value: "high" }] }, runtimeMode: "full-access", cwd: "/tmp/remote" },
    engineRef: { driver: "codex", id: "sess-1" }, status: "idle", needsYou: null, latestAnswerExcerpt: "Done.", latestRunCompletedAt: "2026-12-04T00:00:00Z",
    children: { running: 0, total: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: "2026-12-04T00:00:01Z", epoch: "e1", appliedSeq: 2, cardSeq: 2,
  } as ThreadCard;
}

async function mountRemoteThread() {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const port = hostProviderPort(client);
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-04T00:01:00Z") }}>
      <ProvidersProvider port={port}><ThreadColumn card={remoteCard()} onStarted={vi.fn()} /></ProvidersProvider>
    </HostProvider>,
  ));
  const providersSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers");
  if (!providersSub) throw new Error("Expected subscribe_providers frame");
  act(() => transport.emit({ type: "providers", subId: providersSub.subId, providers: withCodexModel(localModel) }));
  // The thread's machine answers with its own catalog.
  const options = transport.sent.find((f) => f.type === "get_machine_new_thread_options") as (ClientFrame & { reqId: string; machine: unknown }) | undefined;
  if (options) {
    await act(async () => {
      transport.emit({ type: "command_result", reqId: options.reqId, ok: true, value: { machineNewThreadOptions: { projects: [], providers: withCodexModel(remoteModel), worktreeProjectIds: [] } } } as unknown as HostFrame);
      await Promise.resolve();
    });
  }
  cleanup = () => { act(() => { port.dispose(); root.unmount(); }); host.remove(); client.close(); };
  return { host, transport, options };
}

it("a remote thread's model chip shows its own machine's model and effort, no Fast bolt from this Mac, and is read-only with the reason", async () => {
  const { host, transport, options } = await mountRemoteThread();
  const trigger = host.querySelector<HTMLButtonElement>("[data-model-chip-trigger]");
  // This Mac's Fast default must not show on a thread that runs elsewhere.
  expect(host.querySelector("[data-model-chip-speed]")).toBeNull();
  expect(options?.machine).toEqual(MACHINE);
  expect(trigger?.textContent).toContain(MODEL);
  expect(host.querySelector("[data-model-effort-label]")?.textContent).toBe("High");
  expect(trigger?.disabled).toBe(true);
  expect(trigger?.title).toBe("This thread runs on jun's MacBook Pro. Change its model on that machine.");
  act(() => trigger?.click());
  expect(transport.sent.some((f) => f.type === "change_thread")).toBe(false);
});

it("a remote thread's attach button says why it cannot attach and uploads nothing", async () => {
  const { host, transport } = await mountRemoteThread();
  const attach = host.querySelector<HTMLElement>("[data-attach-unavailable]");
  expect(attach?.title).toBe("Attachments can't be sent to a thread on jun's MacBook Pro yet.");
  act(() => attach?.querySelector("button")?.click());
  expect(toastAdd).toHaveBeenCalledWith(expect.objectContaining({ type: "error", title: "Attachments can't be sent to a thread on jun's MacBook Pro yet." }));
  expect(transport.sent.some((f) => f.type === "create_attachment_upload_url")).toBe(false);
});


it("a remote thread's runtime mode shows its mode and cannot be changed from here (change_thread is not forwarded)", async () => {
  const { host, transport } = await mountRemoteThread();
  const mode = host.querySelector<HTMLElement>('[data-resting-block="mode"]');
  expect(mode).not.toBeNull();
  expect(mode?.hasAttribute("inert")).toBe(true);
  expect(mode?.getAttribute("aria-disabled")).toBe("true");
  expect(transport.sent.some((f) => f.type === "change_thread")).toBe(false);
});

