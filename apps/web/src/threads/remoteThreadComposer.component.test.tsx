// @vitest-environment jsdom
// What a person sees in the composer of a thread that runs on another machine (owner report 2026-12-04): the model chip
// shows that machine's model and tier (never this machine's catalog) and is read-only with the reason; the attach button
// uploads to this machine as a draft, and the send carries it to the thread's machine (the host forwards the bytes).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { resetNewThreadWorkspace, setRemoteNewThreadOptions, targetNewThreadMachine } from "../surfaces.ts";
import { setComposerDraftText, composerDraftKeyForThread, getComposerDraft } from "../composer/composerDraftStore.ts";
import { readNewThreadDraft, setNewThreadWorkspace } from "../newThreadDraft.ts";
import { newChatStarter } from "../mux/newChatTerminal.ts";
import { selectCodexModel } from "../test/testSelectModel.ts";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: { data: readonly unknown[]; renderItem: (info: { item: unknown; index: number }) => React.ReactNode }) => (
    <div>{props.data.map((item, index) => <div key={index}>{props.renderItem({ item, index })}</div>)}</div>
  ),
}));
const toastAdd = vi.hoisted(() => vi.fn(() => "toast-1"));
vi.mock("../components/ui/toast.tsx", async (importOriginal) => {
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
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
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
beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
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
  uploadHttpBase: string | null = null;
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

/** This Mac's Codex quota window, used up. */
const exhaustedHere: ServerProviderEntry["usage"] = { providerInstanceId: "codex", checkedAt: "2026-12-04T00:00:30Z",
  windows: [{ id: "5h", kind: "session", label: "5h", usedPercent: 100, exhausted: true, resetsAt: "2099-01-01T00:00:00Z" }] } as ServerProviderEntry["usage"];

async function mountRemoteThread(setup: { readonly uploadHttpBase?: string; readonly remoteThreadCommands?: boolean; readonly localTwin?: boolean; readonly localUsage?: ServerProviderEntry["usage"]; readonly card?: ThreadCard } = {}) {
  const transport = new ScriptedTransport();
  if (setup.uploadHttpBase) transport.uploadHttpBase = setup.uploadHttpBase;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const port = hostProviderPort(client);
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-04T00:01:00Z") }}>
      <ProvidersProvider port={port}><ThreadColumn card={setup.card ?? remoteCard()} onStarted={vi.fn()} /></ProvidersProvider>
    </HostProvider>,
  ));
  const providersSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers");
  if (!providersSub) throw new Error("Expected subscribe_providers frame");
  const localEntries = withCodexModel(localModel).map((e) => e.instanceId === "codex" && setup.localUsage ? { ...e, usage: setup.localUsage } : e);
  act(() => transport.emit({ type: "providers", subId: providersSub.subId, providers: localEntries }));
  if (setup.localTwin) {
    // This Mac also has a thread with the same id (ids are per machine): a bare id resolves to it first.
    const cardsSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards");
    if (!cardsSub) throw new Error("Expected subscribe_cards frame");
    const { machine: _machine, ...local } = remoteCard();
    act(() => {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...local, title: "Local thread", engine: { ...local.engine, runtimeMode: "approval-required" } } as ThreadCard });
      transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 2 } } as HostFrame);
    });
  }
  if (setup.remoteThreadCommands) {
    const statusSub = transport.sent.find((f) => f.type === "subscribe_host_status") as (ClientFrame & { subId: string }) | undefined;
    if (!statusSub) throw new Error("Expected subscribe_host_status frame");
    act(() => transport.emit({ type: "host_status", subId: statusSub.subId, remoteThreadCommands: true } as unknown as HostFrame));
  }
  // The thread's machine answers with its own catalog.
  const options = transport.sent.find((f) => f.type === "get_machine_new_thread_options") as (ClientFrame & { reqId: string; machine: unknown }) | undefined;
  if (options) {
    await act(async () => {
      transport.emit({ type: "command_result", reqId: options.reqId, ok: true, value: { machineNewThreadOptions: { projects: [], providers: withCodexModel(remoteModel), worktreeProjectIds: [] } } } as unknown as HostFrame);
      await Promise.resolve();
    });
  }
  cleanup = () => { act(() => { port.dispose(); root.unmount(); }); host.remove(); client.close(); };
  return { host, transport, options, client };
}

/** Picks a runtime mode in the composer's mode menu, as a person does. */
async function pickRuntimeMode(host: HTMLElement, label: string) {
  const trigger = host.querySelector<HTMLElement>('[aria-label="Runtime mode"]');
  if (!trigger) throw new Error("Expected the runtime mode control");
  await act(async () => { trigger.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 })); trigger.click(); await Promise.resolve(); });
  const option = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) => o.textContent?.includes(label));
  if (!option) throw new Error(`Expected the ${label} option`);
  await act(async () => { option.click(); await Promise.resolve(); });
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
  // The reason rides the app tooltip (HintTooltip describe), which exposes it as the trigger's accessible description.
  expect(trigger?.getAttribute("aria-description")).toBe("This thread runs on jun's MacBook Pro. Change its model on that machine.");
  act(() => trigger?.click());
  expect(transport.sent.some((f) => f.type === "change_thread")).toBe(false);
});

/** The upload POST of the attachment queue (XMLHttpRequest): every body is taken (200). */
class AcceptingXhr {
  static posted: string[] = [];
  status = 0;
  timeout = 0;
  upload = { addEventListener: () => {} };
  private listeners = new Map<string, () => void>();
  private url = "";
  open(_method: string, url: string) { this.url = url; }
  setRequestHeader() {}
  addEventListener(type: string, cb: () => void) { this.listeners.set(type, cb); }
  send() { AcceptingXhr.posted.push(this.url); this.status = 200; queueMicrotask(() => this.listeners.get("load")?.()); }
  abort() { this.listeners.get("abort")?.(); }
}

it("a remote thread's attach button uploads the file to this machine as a draft and the send names it for the thread's machine", async () => {
  vi.stubGlobal("XMLHttpRequest", AcceptingXhr);
  try {
    const { host, transport } = await mountRemoteThread({ uploadHttpBase: "http://paired.test" });
    // The outbox sends once this host's cards are caught up.
    const cards = transport.sent.find((f) => f.type === "subscribe_cards") as (ClientFrame & { subId: string }) | undefined;
    act(() => transport.emit({ type: "cards_caught_up", subId: cards!.subId, cursor: { epoch: "e1", cardSeq: 2 } } as unknown as HostFrame));
    expect(host.querySelector("[data-attach-unavailable]")).toBeNull();
    const fileInput = host.querySelector<HTMLInputElement>('[data-composer-attach="true"] input[type="file"]');
    expect(fileInput).not.toBeNull();
    expect(fileInput?.closest("[inert]")).toBeNull();
    const file = new File(["%PDF-1.7 remote"], "Report.pdf", { type: "application/pdf" });
    Object.defineProperty(fileInput!, "files", { value: [file], configurable: true });
    await act(async () => { fileInput!.dispatchEvent(new Event("change", { bubbles: true })); await Promise.resolve(); });
    // The thread is not on this machine: the upload is a draft of this host (no threadId), never refused up front.
    const create = await vi.waitFor(() => {
      const frame = transport.sent.find((f) => f.type === "create_attachment_upload_url") as (ClientFrame & { reqId: string; threadId?: string }) | undefined;
      if (!frame) throw new Error("no upload yet");
      return frame;
    });
    expect(create.threadId).toBeUndefined();
    await act(async () => {
      transport.emit({ type: "command_result", reqId: create.reqId, ok: true, value: { attachmentUpload: { attachmentId: "att_draft1", relativeUrl: "/api/attachments/upload/.draft.att_draft1.tok", expiresAt: Date.now() + 600_000 } } } as unknown as HostFrame);
      await Promise.resolve();
    });
    await vi.waitFor(() => { if (!AcceptingXhr.posted.includes("http://paired.test/api/attachments/upload/.draft.att_draft1.tok")) throw new Error("not posted"); });
    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    const send = await vi.waitFor(async () => {
      await act(async () => { textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); });
      const frame = transport.sent.find((f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input");
      if (!frame) throw new Error("not sent yet");
      return frame;
    });
    expect(send.threadId).toBe("t-remote");
    expect(send.machine).toEqual(MACHINE);
    expect(send.attachments).toEqual([{ type: "file", id: "att_draft1", name: "Report.pdf", mimeType: "application/pdf", sizeBytes: file.size }]);
    expect(toastAdd).not.toHaveBeenCalledWith(expect.objectContaining({ type: "error" }));
  } finally {
    targetNewThreadMachine(null);
    vi.unstubAllGlobals();
    AcceptingXhr.posted = [];
  }
});

it.each([false, true])("starts with only remote attachments and retires sent files (branch changed before acceptance: %s)", async (changeBranch) => {
  vi.stubGlobal("XMLHttpRequest", AcceptingXhr);
  try {
    const transport = new ScriptedTransport();
    transport.uploadHttpBase = "http://paired.test";
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const port = hostProviderPort(client);
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const opened = vi.fn();
    cleanup = () => { act(() => { targetNewThreadMachine(null); port.dispose(); root.unmount(); }); host.remove(); client.close(); };
    act(() => root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-04T00:01:00Z") }}>
        <ProvidersProvider port={port}><ThreadColumn card={null} onStarted={opened} /></ProvidersProvider>
      </HostProvider>,
    ));
    const providersSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers");
    const entries = demoProviderEntries("2026-12-04T00:00:00Z");
    act(() => transport.emit({ type: "providers", subId: providersSub!.subId, providers: entries }));
    act(() => targetNewThreadMachine(MACHINE));
    act(() => setRemoteNewThreadOptions(MACHINE, [], entries, []));
    const options = transport.sent.find((f) => f.type === "get_machine_new_thread_options") as (ClientFrame & { reqId: string }) | undefined;
    if (options) {
      await act(async () => {
        transport.emit({ type: "command_result", reqId: options.reqId, ok: true, value: { machineNewThreadOptions: { projects: [], providers: entries, worktreeProjectIds: [] } } } as unknown as HostFrame);
        await Promise.resolve();
      });
    }
    selectCodexModel(host);
    const key = composerDraftKeyForThread(null);
    let terminal: Promise<string | null> | undefined;
    await act(async () => {
      terminal = newChatStarter()?.();
      const frame = transport.sent.find(f => f.type === "start_thread")!;
      setComposerDraftText(key, "changed before acceptance");
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadId: "terminal" } });
    });
    await expect(terminal).resolves.toBeNull();
    expect(opened).not.toHaveBeenCalled();
    expect(getComposerDraft(key).text).toBe("changed before acceptance");
    act(() => setComposerDraftText(key, ""));
    const fileInput = host.querySelector<HTMLInputElement>('[data-composer-attach="true"] input[type="file"]');
    expect(fileInput).not.toBeNull();
    const file = new File(["%PDF-1.7 first-turn"], "FirstTurn.pdf", { type: "application/pdf" });
    Object.defineProperty(fileInput!, "files", { value: [file], configurable: true });
    await act(async () => { fileInput!.dispatchEvent(new Event("change", { bubbles: true })); await Promise.resolve(); });
    const create = await vi.waitFor(() => {
      const frame = transport.sent.find((f) => f.type === "create_attachment_upload_url") as (ClientFrame & { reqId: string; threadId?: string }) | undefined;
      if (!frame) throw new Error("no draft upload yet");
      return frame;
    });
    expect(create.threadId).toBeUndefined();
    await act(async () => {
      transport.emit({ type: "command_result", reqId: create.reqId, ok: true, value: { attachmentUpload: { attachmentId: "att_start1", relativeUrl: "/api/attachments/upload/.draft.att_start1.tok", expiresAt: Date.now() + 600_000 } } } as unknown as HostFrame);
      await Promise.resolve();
    });
    await vi.waitFor(() => { if (!AcceptingXhr.posted.includes("http://paired.test/api/attachments/upload/.draft.att_start1.tok")) throw new Error("not posted"); });
    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    const startFrame = await vi.waitFor(async () => {
      await act(async () => { textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); });
      const frame = transport.sent.find((f): f is Extract<ClientFrame, { type: "start_thread" }> => f.type === "start_thread" && Boolean(f.attachments?.length));
      if (!frame) throw new Error("start_thread not sent yet");
      return frame;
    });
    expect(startFrame.machine).toEqual(MACHINE);
    expect(startFrame.text).toBe("");
    expect(startFrame.attachments).toEqual([{ type: "file", id: "att_start1", name: "FirstTurn.pdf", mimeType: "application/pdf", sizeBytes: file.size }]);
    expect(host.textContent).toContain("FirstTurn.pdf");
    if (changeBranch) act(() => setNewThreadWorkspace({ branch: "next" }));
    vi.useFakeTimers();
    await act(async () => transport.emit({ type: "command_result", reqId: startFrame.reqId, ok: true, value: { threadId: "accepted" } }));
    const status = () => host.querySelector('[data-composer-lane][role="status"]')?.textContent;
    expect(host.textContent).not.toContain("FirstTurn.pdf");
    if (changeBranch) {
      expect(readNewThreadDraft().workspace.branch).toBe("next");
      expect(status()).toBeUndefined();
    } else expect(status()).toContain(MACHINE.name);
    expect(toastAdd).not.toHaveBeenCalledWith(expect.objectContaining({ type: "success" }));
    act(() => setComposerDraftText(key, "next draft"));
    expect(status()).toBeUndefined();
    const sub = transport.sent.find(f => f.type === "subscribe_cards")!;
    await act(async () => {
      transport.emit({ type: "card_changed", subId: sub.subId, card: { ...remoteCard(), id: "accepted" } });
      await vi.advanceTimersByTimeAsync(8000);
    });
    expect(status()).toBeUndefined();
    expect(getComposerDraft(key).text).toBe("next draft");
    expect(opened).not.toHaveBeenCalled();
    act(() => setComposerDraftText(key, ""));
    expect(toastAdd).not.toHaveBeenCalledWith(expect.objectContaining({ type: "error" }));
  } finally {
    vi.useRealTimers();
    targetNewThreadMachine(null);
    vi.unstubAllGlobals();
    AcceptingXhr.posted = [];
  }
});

it("a remote thread's runtime mode shows its mode and cannot be changed from here (change_thread is not forwarded)", async () => {
  const { host, transport } = await mountRemoteThread();
  const mode = host.querySelector<HTMLElement>('[data-resting-block="mode"]');
  expect(mode).not.toBeNull();
  expect(mode?.hasAttribute("inert")).toBe(true);
  expect(mode?.getAttribute("aria-disabled")).toBe("true");
  expect(transport.sent.some((f) => f.type === "change_thread")).toBe(false);
});


it("with a host that forwards thread commands, a remote thread's model chip and runtime mode work and reach its machine", async () => {
  const { host, transport } = await mountRemoteThread({ remoteThreadCommands: true });
  const trigger = host.querySelector<HTMLButtonElement>("[data-model-chip-trigger]");
  expect(trigger?.disabled).toBe(false);
  expect(trigger?.hasAttribute("aria-description")).toBe(false);
  const mode = host.querySelector<HTMLElement>('[data-resting-block="mode"]');
  expect(mode?.hasAttribute("inert")).toBe(false);
  expect(transport.sent.some((f) => f.type === "change_thread")).toBe(false);
});

it("with a local thread of the same id, changing the remote thread's mode changes the remote thread on its machine, never the local one", async () => {
  const { host, transport, client } = await mountRemoteThread({ remoteThreadCommands: true, localTwin: true });
  expect(client.getSnapshot().state.cards["t-remote"]?.machine).toBeUndefined();
  await pickRuntimeMode(host, "Supervised");
  const changes = transport.sent.filter((f) => f.type === "change_thread");
  expect(changes).toEqual([expect.objectContaining({ threadId: "t-remote", machine: MACHINE })]);
});

it("a remote mode change whose answer was lost is retried with the same request key, so its machine applies it once", async () => {
  const { host, transport } = await mountRemoteThread({ remoteThreadCommands: true });
  await pickRuntimeMode(host, "Supervised");
  const first = transport.sent.filter((f) => f.type === "change_thread").at(-1) as (ClientFrame & { reqId: string; clientRequestId: string }) | undefined;
  if (!first) throw new Error("Expected change_thread");
  await act(async () => {
    transport.emit({ type: "command_result", reqId: first.reqId, ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet; it may still apply.", retryable: false } } as unknown as HostFrame);
    await Promise.resolve();
  });
  await pickRuntimeMode(host, "Supervised");
  const retries = transport.sent.filter((f) => f.type === "change_thread") as unknown as { clientRequestId: string }[];
  expect(retries).toHaveLength(2);
  expect(retries[1]!.clientRequestId).toBe(first.clientRequestId);
});

it("a remote thread's composer shows no quota from this Mac's usage (its machine has its own account and limits)", async () => {
  const { host } = await mountRemoteThread({ localUsage: exhaustedHere });
  expect(host.querySelector("[data-composer-usage-chip]")).toBeNull();
  expect(host.textContent).not.toContain("Quota reached");
  expect(host.textContent).not.toContain("Usage limit reached");
});

it("a thread on this Mac still shows this Mac's quota", async () => {
  const { machine: _machine, ...local } = remoteCard();
  const { host } = await mountRemoteThread({ localUsage: exhaustedHere, card: local as ThreadCard });
  expect(host.textContent).toContain("Usage limit reached");
});


it("shows a held first run in the real thread composer and clears it on release", async () => {
  const { machine: _machine, ...card } = remoteCard();
  const { host, transport } = await mountRemoteThread({ card: { ...card, status: "queued" } as ThreadCard });
  const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
  if (!sub) throw new Error("Expected host status subscription");
  const status = (ids: string[]) => ({ type: "host_status", subId: sub.subId,
    pressure: { level: "critical", hardHold: true, reasons: [{ signal: "memory", level: "critical", message: "Memory critical; start after 90 seconds healthy" }] },
    admission: { running: 0, waiting: ids.length, waitingThreadIds: ids, maxRuns: null } } as unknown as HostFrame);
  act(() => transport.emit(status([card.id])));
  expect(host.querySelector('[data-status-banner="pressure-hold"]')?.textContent).toContain("Memory critical; start after 90 seconds healthy");
  act(() => transport.emit(status([])));
  expect(host.querySelector('[data-status-banner="pressure-hold"]')).toBeNull();
});
