// Screen test for the owner bug of 2026-12-04: this Mac's coordinator launched a lane on another machine, the lane
// started review and gate tasks there (depth 2), and from this Mac neither a goat-thread link to such a task (in a
// report) nor the lane's own "Open chat" / Agents full view opened it: the id went to this machine's route and showed
// the new-thread hero. GOAT 1 opens the environment the link resolves to (MarkdownThreadLink.tsx:40 @916b5ccc).
// The transport below plays the person's host: the studio's cards arrive with their machine, a thread subscription
// that names the studio is answered by the studio (FakeHost) with the machine stripped, as remote_thread.rs forwards it.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { userEvent, page } from "vitest/browser";
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import type { ClientFrame, HostFrame } from "../host/wire";
import type { ConnectionState, Transport } from "../host/transport";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { memoryStorage } from "../host/outbox";
import { demoWorld } from "../host/demoWorld";
import { blankCard, FakeHost, item, line } from "../host/fakeHost";
import { threadKey } from "../host/threadIdentity";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState";
import { resolveV1Navigation } from "../ui-state/v1Navigation";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";

const STUDIO: MachineRef = { nodeId: "peer-b", name: "Mac Studio" };
const ON_STUDIO = new Set(["t-lane", "t-review", "t-cold", "t-copy"]);
// A thread older than the hot cards the person's host keeps for the studio: its card comes only once the app asks
// locate_thread (the host pins it and replays the studio's cards; goat2-mesh MachineCards::pin).
const COLD = new Set(["t-cold"]);
const AT = "2026-12-04T10:00:00.000Z";

function world() {
  const w = demoWorld();
  const coordinator = blankCard("t-coord", "user", "Coordinator", AT, { botId: null, parent: null, model: "test", cwd: "/demo" });
  const lane = blankCard("t-lane", "user", "Lane on the studio", AT, { botId: null, parent: null, model: "test", cwd: "/demo" });
  const review = blankCard("t-review", "worker", "Review round 1", AT, { botId: null, parent: { threadId: "t-lane", byItemId: "call-review" }, model: "test", cwd: "/demo" });
  const turn = (threadId: string, text: string, extra: Parameters<typeof line>[2][] = [], finished = true) => [
    line(1, AT, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "go", clientRequestId: "cr-1" }),
    line(2, AT, { type: "run.started", runId: "r1", inputIds: ["in-1"], generation: 1, engineRef: null }),
    ...extra.map((event, i) => line(3 + i, AT, event)),
    line(3 + extra.length, AT, { type: "item.completed", runId: "r1", engineLocator: null, item: item(threadId, "r1", "answer", AT, { type: "assistant_message", messageId: "m-1", text, streaming: false } as never) }),
    ...(finished ? [line(4 + extra.length, AT, { type: "run.finished", runId: "r1", outcome: "completed" })] : []),
  ];
  w.threads["t-coord"] = { card: { ...coordinator, appliedSeq: 4 }, lines: turn("t-coord", "Lane report: review is in [Review round 1](goat-thread://v1/t-review).") };
  // The lane is still working (its run open), so its work rows show unfolded, as while a lane runs its tasks.
  w.threads["t-lane"] = { card: { ...lane, status: "running", activeRunId: "r1", appliedSeq: 4, children: { total: 1, running: 0 } }, lines: turn("t-lane", "Started the review.", [
    { type: "item.completed", runId: "r1", engineLocator: null, item: item("t-lane", "r1", "created-review", AT, { type: "thread_created", targetThreadId: "t-review", targetRunId: null, targetProviderInstanceId: "codex", targetModel: "test" } as never) },
  ], false) };
  w.threads["t-review"] = { card: { ...review, appliedSeq: 4 }, lines: turn("t-review", "Review transcript: no P0 or P1.") };
  const cold = blankCard("t-cold", "worker", "Old gate run", AT, { botId: null, parent: { threadId: "t-lane", byItemId: "call-old" }, model: "test", cwd: "/demo" });
  w.threads["t-cold"] = { card: { ...cold, appliedSeq: 4 }, lines: turn("t-cold", "Old gate transcript: all green.") };
  return w;
}

/** The person's host: the studio's threads are another machine's (cards carry it, subscriptions name it). */
class TwoMachines implements Transport {
  private readonly inner: FakeHost;
  readonly sent: ClientFrame[] = [];
  private cbs: Array<(frame: HostFrame) => void> = [];
  private readonly remoteSubs = new Set<string>();
  private readonly withheld = new Map<string, HostFrame>();
  private readonly remoteBoard: boolean;
  constructor(inner: FakeHost, remoteBoard = false) { this.remoteBoard = remoteBoard; this.inner = inner; inner.onFrame((frame) => this.receive(frame)); }
  get state(): ConnectionState { return this.inner.state; }
  onState(cb: (state: ConnectionState) => void) { return this.inner.onState(cb); }
  onFrame(cb: (frame: HostFrame) => void) { this.cbs.push(cb); return () => { this.cbs = this.cbs.filter((c) => c !== cb); }; }
  close() { this.inner.close(); }
  send(frame: ClientFrame) {
    this.sent.push(frame);
    if (frame.type === "locate_thread" && ON_STUDIO.has(frame.threadId)) {
      this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadLocation: { threadId: frame.threadId, outcome: "remote", machine: STUDIO } } } as HostFrame);
      const card = this.withheld.get(frame.threadId);
      this.withheld.delete(frame.threadId);
      if (card) this.emit(card);
      return;
    }
    const named = (frame as { machine?: MachineRef | null }).machine ?? null;
    if ((frame.type === "open_machine" || frame.type === "set_machine_interest") && named?.nodeId === STUDIO.nodeId) {
      this.emit({ type: "command_result", reqId: frame.reqId, ok: true } as HostFrame);
      return;
    }
    if (named?.nodeId === STUDIO.nodeId && "threadId" in frame && ON_STUDIO.has(String(frame.threadId))) {
      if (frame.type === "subscribe_thread") this.remoteSubs.add(frame.subId);
      const { machine: _machine, ...local } = frame as ClientFrame & { machine?: unknown };
      this.inner.send(local as ClientFrame);
      return;
    }
    this.inner.send(frame);
  }
  private emit(frame: HostFrame) { for (const cb of this.cbs) cb(frame); }
  private receive(frame: HostFrame) {
    if (frame.type === "host_status") {
      const { remoteBoard: _old, ...status } = frame;
      this.emit({ ...status, boardWs: true, ...(this.remoteBoard ? { remoteBoard: true } : {}) });
      return;
    }
    if (frame.type === "card_changed" && ON_STUDIO.has(frame.card.id)) {
      const relayed: HostFrame = { ...frame, card: { ...frame.card, machine: STUDIO } };
      if (COLD.has(frame.card.id)) this.withheld.set(frame.card.id, relayed);
      else this.emit(relayed);
      return;
    }
    if ("subId" in frame && typeof frame.subId === "string" && this.remoteSubs.has(frame.subId) && (frame.type as string) !== "command_result") {
      this.emit({ ...frame, machine: STUDIO } as HostFrame);
      return;
    }
    this.emit(frame);
  }
}

const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

function mount(threadId: string, remoteBoard = false) {
  const transport = new TwoMachines(new FakeHost(world(), { runStepMs: 60_000 }), remoteBoard);
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div");
  host.style.cssText = "height:720px;width:1100px;display:flex";
  document.body.append(host);
  const root = createRoot(host);
  let current: UiState = { ...DEFAULT_UI, mode: "threads", threadId };
  function Screen() {
    const [ui, setState] = useState<UiState>(current);
    current = ui;
    // The app's frame: a lifted v1 navigation becomes a UiState patch (App.tsx with v1Navigation.ts).
    setGoat2Navigator((options) => {
      const patch = resolveV1Navigation({ pathname: String(options.to) }, { bots: [], projects: [] });
      if (patch) setState((s) => ({ ...s, ...patch }));
    });
    return <ThreadMode ui={ui} setUi={(patch) => setState((s) => ({ ...s, ...(typeof patch === "function" ? patch(s) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} />;
  }
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Screen /></HostProvider>);
  cleanups.push(() => { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef(threadKey("t-lane", STUDIO))); client.close(); host.remove(); });
  return { host, client, transport, ui: () => current };
}

const studioSubscription = (sent: ReadonlyArray<ClientFrame>, threadId: string) =>
  sent.some((frame) => frame.type === "subscribe_thread" && frame.threadId === threadId && frame.machine?.nodeId === STUDIO.nodeId);

it("a goat-thread link in a local report opens the studio's review task on the studio", async () => {
  const { host, transport, ui } = mount("t-coord");
  const link = await vi.waitFor(() => {
    const button = host.querySelector<HTMLButtonElement>('[data-markdown-thread-link="t-review"]');
    expect(button?.textContent).toBe("Review round 1");
    return button!;
  });
  link.click();
  await vi.waitFor(() => expect(ui().threadId).toBe(threadKey("t-review", STUDIO)));
  await vi.waitFor(() => expect(host.textContent).toContain("Review transcript: no P0 or P1."));
  expect(studioSubscription(transport.sent, "t-review")).toBe(true);
});

it("the studio lane's Open chat opens its child on the studio", async () => {
  const { host, transport, ui } = mount(threadKey("t-lane", STUDIO));
  await vi.waitFor(() => expect(host.textContent).toContain("Started the review."));
  const openChat = await vi.waitFor(() => {
    const button = [...host.querySelectorAll<HTMLButtonElement>("button")].find((node) => node.textContent?.trim() === "Open chat");
    expect(button).toBeDefined();
    return button!;
  });
  openChat.click();
  await vi.waitFor(() => expect(ui().threadId).toBe(threadKey("t-review", STUDIO)));
  await vi.waitFor(() => expect(host.textContent).toContain("Review transcript: no P0 or P1."));
  expect(host.textContent).not.toContain("What should we");
  expect(studioSubscription(transport.sent, "t-review")).toBe(true);
});

it("a studio thread whose card has not arrived says where it is instead of the new-thread hero", async () => {
  const { host, transport } = mount(threadKey("t-elsewhere", STUDIO));
  await vi.waitFor(() => expect(host.querySelector('[data-remote-thread-pending="peer-b"]')?.textContent).toContain("On Mac Studio"));
  // The view asks the host to link the studio so the card can arrive.
  expect(transport.sent.some((frame) => frame.type === "set_machine_interest" && frame.machine.nodeId === STUDIO.nodeId && frame.level === "focus")).toBe(true);
});

it("the studio lane's Agents panel full view opens its child on the studio", async () => {
  const { host, transport, ui } = mount(threadKey("t-lane", STUDIO));
  await vi.waitFor(() => expect(host.textContent).toContain("Started the review."));
  const toggle = await vi.waitFor(() => {
    const button = host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]');
    expect(button).not.toBeNull();
    return button!;
  });
  if (document.querySelector('[data-thread-details-panel="inline"], [data-thread-details-panel="popover"]') === null) toggle.click();
  const openAgents = await vi.waitFor(() => {
    const dialog = document.querySelector('[data-thread-details-panel="inline"], [data-thread-details-panel="popover"]');
    const button = dialog?.querySelector<HTMLButtonElement>('[data-lineage-previous-open], [data-lineage-open-agents]') ?? undefined;
    expect(button).toBeDefined();
    return button!;
  });
  openAgents.click();
  const panel = await vi.waitFor(() => {
    const node = document.querySelector<HTMLElement>('[aria-label="Agents"]');
    expect(node).not.toBeNull();
    return node!;
  });
  await vi.waitFor(() => expect(panel.querySelector("[data-worker-history]")).not.toBeNull());
  panel.querySelector<HTMLButtonElement>("[data-worker-history]")!.click();
  const row = await vi.waitFor(() => {
    const button = panel.querySelector<HTMLButtonElement>('[aria-label="Details for Review round 1"]');
    expect(button).not.toBeNull();
    return button!;
  });
  row.click();
  const fullView = await vi.waitFor(() => {
    const button = [...panel.querySelectorAll("button")].find((node) => node.getAttribute("aria-label") === "Full View" || node.textContent?.trim() === "Full View");
    expect(button).toBeDefined();
    return button!;
  });
  fullView.click();
  await vi.waitFor(() => expect(ui().threadId).toBe(threadKey("t-review", STUDIO)));
  await vi.waitFor(() => expect(host.textContent).toContain("Review transcript: no P0 or P1."));
  expect(studioSubscription(transport.sent, "t-review")).toBe(true);
});

it("a studio thread older than the cards this app holds opens once the host is asked where it is", async () => {
  const { host, transport, ui } = mount(threadKey("t-cold", STUDIO));
  await vi.waitFor(() => expect(transport.sent.some((frame) => frame.type === "locate_thread" && frame.threadId === "t-cold")).toBe(true));
  await vi.waitFor(() => expect(host.textContent).toContain("Old gate transcript: all green."));
  expect(ui().threadId).toBe(threadKey("t-cold", STUDIO));
  expect(host.querySelector("[data-remote-thread-pending]")).toBeNull();
  expect(studioSubscription(transport.sent, "t-cold")).toBe(true);
});

it.each([true, false])("gates the remote Board tab, counts and slash command on remoteBoard=%s", async remoteBoard => {
  await page.viewport(1440, 900);
  const key = threadKey("t-copy", STUDIO);
  const ref = rightPanelThreadRef(key);
  useRightPanelStore.getState().removeThread(ref);
  const { host, transport } = mount(key, remoteBoard);
  cleanups.push(() => useRightPanelStore.getState().removeThread(ref));
  const toggle = () => host.querySelector<HTMLButtonElement>("[data-right-panel-toggle]");
  const editor = () => host.querySelector<HTMLElement>('[data-testid="composer-editor"]');
  const slash = () => document.querySelector<HTMLElement>('[data-composer-item-id="slash:board"]');
  const chip = () => host.querySelector<HTMLButtonElement>('[data-board-count-placement="chip"]');
  const tab = () => host.querySelector('[role="tab"] [data-board-count-placement="tab"]');
  await vi.waitFor(() => expect(editor()).toBeTruthy());
  editor()!.focus();
  await userEvent.keyboard("/");
  await vi.waitFor(() => expect(document.querySelector('[data-composer-item-id^="slash:"]')).toBeTruthy());
  const offered = Boolean(slash());
  await userEvent.keyboard("{Backspace}");
  expect(offered).toBe(remoteBoard);
  if (remoteBoard) {
    await vi.waitFor(() => expect(toggle()?.querySelector('[data-board-count-placement="toggle"]') ?? host.querySelector("#board-panel-toggle-count")).toBeTruthy());
    expect(transport.sent).toContainEqual(expect.objectContaining({ type: "subscribe_board", boardId: "brd_t-copy", machine: STUDIO }));
    expect(transport.sent).toContainEqual(expect.objectContaining({ type: "board_action", machine: STUDIO }));
  }
  toggle()!.click();
  await vi.waitFor(() => expect(toggle()?.getAttribute("aria-pressed")).toBe("true"));
  if (remoteBoard) {
    await vi.waitFor(() => expect(chip()).toBeTruthy());
    chip()!.click();
    await vi.waitFor(() => expect(tab()?.closest('[role="tab"]')?.textContent).toContain("Board"));
  } else {
    expect(chip()).toBeNull();
    expect(tab()).toBeNull();
    expect(host.querySelector("#board-panel-toggle-count")).toBeNull();
    expect(transport.sent.some(f => f.type === "subscribe_board" || f.type === "board_action")).toBe(false);
  }
});
