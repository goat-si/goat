// @vitest-environment jsdom
// #6208: a Hub bot conversation opened from Threads (main bot, member bot, a bot chat tab; on the Hub itself or on a
// secondary) sends under the Hub's current fence, as Bot Home does. A moved Hub or one without a ready roster sends
// nothing unfenced, and a standalone bot conversation sends exactly as before.
import { act, forwardRef } from "react";
import type { V1ComposerEditorHandle } from "../surfaces.ts";
import { resetNewThreadWorkspace } from "../surfaces.ts";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: { data: readonly unknown[]; renderItem: (info: { item: unknown; index: number }) => React.ReactNode }) => (
    <div>{props.data.map((item, index) => <div key={index}>{props.renderItem({ item, index })}</div>)}</div>
  ),
}));
let editor: V1ComposerEditorHandle | null = null;
vi.mock("../surfaces.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../surfaces.ts")>();
  return { ...actual, V1ComposerEditor: forwardRef<V1ComposerEditorHandle, React.ComponentProps<typeof actual.V1ComposerEditor>>((props, ref) => <actual.V1ComposerEditor {...props} ref={(value) => { editor = value; if (typeof ref === "function") ref(value); else if (ref) ref.current = value; }} />) };
});
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadColumn } from "./ThreadMode.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { BotProfile, ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import { poolMainReaderFor } from "../bot-home/poolMainBot.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const origRO = globalThis.ResizeObserver;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
const origFonts = Object.getOwnPropertyDescriptor(document, "fonts");

beforeEach(() => {
  Object.defineProperty(document, "fonts", { configurable: true, value: { addEventListener: vi.fn(), removeEventListener: vi.fn(), ready: Promise.resolve() } });
  window.localStorage.clear();
  resetNewThreadWorkspace();
  window.matchMedia = vi.fn((query: string) => ({ matches: false, media: query, onchange: null, addEventListener: vi.fn(), removeEventListener: vi.fn(), addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn(() => false) })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => { cb(0); return 1; }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  if (typeof globalThis.ResizeObserver === "undefined") globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  editor = null;
  resetNewThreadWorkspace();
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  globalThis.ResizeObserver = origRO;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  if (origFonts) Object.defineProperty(document, "fonts", origFonts);
  else Reflect.deleteProperty(document, "fonts");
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

const STUDIO = { nodeId: "studio", name: "Studio" };
const LAPTOP = { nodeId: "laptop", name: "Laptop" };
const face = { shape: "goat", color: "#0169CC", goat: false } as BotProfile["face"];
const MAIN = { botId: "goat", name: "GOAT", purpose: "Your main bot", face, role: "main", sessionThreadId: "hub-main", chatTabs: [{ threadId: "hub-main-tab" }] } as BotProfile;
const MEMBER = { botId: "reviewer", name: "Code Review", purpose: "Reviews changes", face, role: "member", sessionThreadId: "hub-reviewer" } as BotProfile;
const ROSTER = { "origin/goat": "goat", "origin/reviewer": "reviewer" };
const owner = (nodeId: string, generation: string, phase = "ready") =>
  ({ v: 1, clusterId: "fleet", nodeId, generation, rosterRevision: "1", phase, roster: ROSTER });
const fence = (nodeId: string, generation: string) => ({ clusterId: "fleet", nodeId, generation, rosterRevision: "1" });
const HUB_REFUSAL = "The Hub or its bot list changed or is unavailable. Reopen the chat before sending.";

function botCard(id: string, botId: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id, kind: "bot", title: id, projectId: null, botId, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "/tmp/bot" },
    engineRef: { driver: "codex", id: "sess-" + id }, status: "idle", needsYou: null, latestAnswerExcerpt: "Done.",
    latestRunCompletedAt: "2026-12-17T00:00:00Z", children: { running: 0, total: 0 }, followUpMode: "steer", archivedAt: null,
    updatedAt: "2026-12-17T00:00:01Z", epoch: "e1", appliedSeq: 2, cardSeq: 2, ...patch,
  } as ThreadCard;
}

/** The main window's Workspace watches the Hub roster for Bot Home; a desktop thread popout has no Workspace. */
function mount(card: ThreadCard, window: "main" | "popout" = "main") {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const port = hostProviderPort(client);
  const stopWorkspace = window === "main" ? poolMainReaderFor(client).subscribe(() => {}) : () => {};
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-17T00:01:00Z") }}>
      <ProvidersProvider port={port}><ThreadColumn card={card} onStarted={vi.fn()} /></ProvidersProvider>
    </HostProvider>,
  ));
  const cardsSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards");
  if (!cardsSub) throw new Error("Expected subscribe_cards frame");
  act(() => {
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card } as HostFrame);
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 2 } } as HostFrame);
  });
  const providersSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers");
  if (providersSub) act(() => transport.emit({ type: "providers", subId: providersSub.subId, providers: demoProviderEntries("2026-12-17T00:00:00Z") }));
  cleanup = () => { act(() => { port.dispose(); root.unmount(); }); stopWorkspace(); host.remove(); client.close(); };
  const status = (fields: Record<string, unknown>) => {
    const sub = transport.sent.find((f) => f.type === "subscribe_host_status") as (ClientFrame & { subId: string }) | undefined;
    if (!sub) throw new Error("Expected subscribe_host_status frame");
    act(() => transport.emit({ type: "host_status", subId: sub.subId, ...fields } as unknown as HostFrame));
  };
  /** Answers the newest list_bots read (the Pool reader's verified roster). */
  const roster = async (bots: BotProfile[], machine?: { nodeId: string }) => {
    const reads = transport.sent.filter((f): f is Extract<ClientFrame, { type: "list_bots" }> => f.type === "list_bots");
    const read = reads.at(-1);
    if (!read) throw new Error("Expected list_bots");
    expect(read.machine?.nodeId).toBe(machine?.nodeId);
    await act(async () => {
      transport.emit({ type: "command_result", reqId: read.reqId, ok: true, value: { bots } } as unknown as HostFrame);
      await Promise.resolve();
    });
  };
  const send = async (text: string) => {
    if (!editor) throw new Error("missing editor");
    act(() => editor!.setValue(text));
    await act(async () => {
      host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    await act(async () => { await Promise.resolve(); });
  };
  const sends = () => transport.sent.filter((f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input");
  return { host, client, transport, status, roster, send, sends };
}

describe("a Hub bot conversation opened from Threads (#6208)", () => {
  it("on the Hub itself, the main bot's session sends with the Hub's fence and no machine", async () => {
    const t = mount(botCard("hub-main", "goat"));
    t.status({ poolOwner: owner(STUDIO.nodeId, "1") });
    await t.roster([MAIN, MEMBER]);
    await t.send("Prepare the release notes.");
    await vi.waitFor(() => expect(t.sends()).toHaveLength(1));
    const frame = t.sends()[0]!;
    expect(frame).toMatchObject({ threadId: "hub-main", text: "Prepare the release notes.", expectedPoolOwner: fence(STUDIO.nodeId, "1") });
    expect(frame.machine).toBeUndefined();
  });

  it("in a thread popout, where no Bot Home watches the Hub, the conversation reads the roster itself", async () => {
    const t = mount(botCard("hub-main", "goat", { machine: STUDIO }), "popout");
    t.status({ remoteBots: true, poolMain: { nodeId: STUDIO.nodeId, botId: "goat" }, poolOwner: owner(STUDIO.nodeId, "7") });
    await t.roster([MAIN, MEMBER], STUDIO);
    await t.send("Ship it.");
    await vi.waitFor(() => expect(t.sends()).toHaveLength(1));
    expect(t.sends()[0]).toMatchObject({ threadId: "hub-main", machine: { nodeId: STUDIO.nodeId }, expectedPoolOwner: fence(STUDIO.nodeId, "7") });
  });

  it("on a secondary, a member bot's session and a bot chat tab send to the Hub's machine with its fence", async () => {
    for (const card of [botCard("hub-reviewer", "reviewer", { machine: STUDIO }), botCard("hub-main-tab", "goat", { machine: STUDIO })]) {
      const t = mount(card);
      t.status({ remoteBots: true, poolMain: { nodeId: STUDIO.nodeId, botId: "goat" }, poolOwner: owner(STUDIO.nodeId, "4") });
      await t.roster([MAIN, MEMBER], STUDIO);
      await t.send("Check the keyboard shortcuts.");
      await vi.waitFor(() => expect(t.sends()).toHaveLength(1));
      expect(t.sends()[0]).toMatchObject({ threadId: card.id, machine: { nodeId: STUDIO.nodeId }, expectedPoolOwner: fence(STUDIO.nodeId, "4"), text: "Check the keyboard shortcuts." });
      cleanup?.();
      cleanup = null;
    }
  });

  it("a running bot conversation's steer carries the fence too", async () => {
    const t = mount(botCard("hub-reviewer", "reviewer", { machine: STUDIO, status: "running", activeRunId: "run-1" } as Partial<ThreadCard>));
    t.status({ remoteBots: true, poolMain: { nodeId: STUDIO.nodeId, botId: "goat" }, poolOwner: owner(STUDIO.nodeId, "2") });
    await t.roster([MAIN, MEMBER], STUDIO);
    await t.send("Stop after the lint step.");
    await vi.waitFor(() => expect(t.sends()).toHaveLength(1));
    expect(t.sends()[0]).toMatchObject({ mode: "steer", expectedPoolOwner: fence(STUDIO.nodeId, "2") });
  });

  it("after the Hub moved to another machine, the old machine's conversation sends nothing and keeps the text", async () => {
    const t = mount(botCard("hub-reviewer", "reviewer", { machine: STUDIO }));
    t.status({ remoteBots: true, poolMain: { nodeId: LAPTOP.nodeId, botId: "goat" }, poolOwner: owner(LAPTOP.nodeId, "5") });
    await t.roster([MAIN, MEMBER], LAPTOP);
    await t.send("Is this still the Hub?");
    expect(t.sends()).toHaveLength(0);
    expect(t.host.textContent).toContain(HUB_REFUSAL);
    expect(editor?.getValue()).toContain("Is this still the Hub?");
  });

  it("while the Hub is not ready (offline or preparing), nothing goes out and the text stays", async () => {
    const t = mount(botCard("hub-reviewer", "reviewer", { machine: STUDIO }));
    t.status({ remoteBots: true, poolMain: { nodeId: STUDIO.nodeId, botId: "goat" }, poolOwner: owner(STUDIO.nodeId, "3", "unavailable") });
    await t.send("Are you there?");
    expect(t.client.getSnapshot().outbox).toHaveLength(0);
    expect(t.host.textContent).toContain(HUB_REFUSAL);
    expect(editor?.getValue()).toContain("Are you there?");
    expect(t.sends()).toHaveLength(0);
  });

  it("a send pinned before an open approval is declined goes nowhere when the Hub restarts meanwhile", async () => {
    const card = botCard("hub-reviewer", "reviewer", { machine: STUDIO });
    const t = mount(card);
    t.status({ remoteBots: true, poolMain: { nodeId: STUDIO.nodeId, botId: "goat" }, poolOwner: owner(STUDIO.nodeId, "1") });
    await t.roster([MAIN, MEMBER], STUDIO);
    const sub = t.transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread" && f.machine?.nodeId === STUDIO.nodeId);
    if (!sub) throw new Error("Expected the thread subscription");
    await act(async () => {
      t.transport.emit({ type: "thread_event", subId: sub.subId, threadId: card.id, machine: STUDIO, line: { v: 1, seq: 1, at: "2026-12-17T00:00:00Z", type: "request.opened", requestId: "r1", runId: null, itemId: null, kind: "approval", summary: "Run the migration?" } } as unknown as HostFrame);
      t.transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: card.id, machine: STUDIO, cursor: { epoch: "e1", seq: 1 } } as unknown as HostFrame);
      await Promise.resolve();
    });
    await t.send("Use the other approach.");
    const decline = await vi.waitFor(() => {
      const frame = t.transport.sent.find((f): f is Extract<ClientFrame, { type: "resolve_request" }> => f.type === "resolve_request");
      if (!frame) throw new Error("the approval is not declined yet");
      return frame;
    });
    // The Hub restarts on the same machine while the approval is being declined.
    t.status({ remoteBots: true, poolMain: { nodeId: STUDIO.nodeId, botId: "goat" }, poolOwner: owner(STUDIO.nodeId, "2") });
    await t.roster([MAIN, MEMBER], STUDIO);
    await act(async () => {
      t.transport.emit({ type: "command_result", reqId: decline.reqId, ok: true, value: {} } as unknown as HostFrame);
      await Promise.resolve();
    });
    await act(async () => { await Promise.resolve(); });
    await vi.waitFor(() => expect(t.host.textContent).toContain(HUB_REFUSAL));
    expect(t.sends()).toHaveLength(0);
  });

  it("while a known Hub's roster is still being read, nothing is queued and the text stays", async () => {
    const t = mount(botCard("hub-reviewer", "reviewer", { machine: STUDIO }));
    t.status({ remoteBots: true, poolMain: { nodeId: STUDIO.nodeId, botId: "goat" }, poolOwner: owner(STUDIO.nodeId, "1") });
    await t.send("Ready yet?");
    expect(t.client.getSnapshot().outbox).toHaveLength(0);
    expect(t.host.textContent).toContain(HUB_REFUSAL);
    expect(editor?.getValue()).toContain("Ready yet?");
  });

  it("a bot the Hub's roster no longer holds sends nothing", async () => {
    const t = mount(botCard("hub-reviewer", "reviewer", { machine: STUDIO }));
    t.status({ remoteBots: true, poolMain: { nodeId: STUDIO.nodeId, botId: "goat" }, poolOwner: owner(STUDIO.nodeId, "1") });
    await t.roster([MAIN], STUDIO);
    await t.send("Review this.");
    expect(t.sends()).toHaveLength(0);
    expect(t.host.textContent).toContain(HUB_REFUSAL);
  });

  it("without a Hub, a bot conversation sends exactly as before", async () => {
    const t = mount(botCard("solo-main", "goat"));
    t.status({ pressure: { level: "ok", hardHold: false, reasons: [] } });
    await t.send("Hello there.");
    await vi.waitFor(() => expect(t.sends()).toHaveLength(1));
    const frame = t.sends()[0]!;
    expect(frame).toMatchObject({ threadId: "solo-main", text: "Hello there." });
    expect(frame.expectedPoolOwner).toBeUndefined();
    expect(frame.machine).toBeUndefined();
  });
});
