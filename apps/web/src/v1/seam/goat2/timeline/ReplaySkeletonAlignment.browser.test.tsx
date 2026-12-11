// Screen-level browser test: the replay skeleton a thread shows while its history is on the way stands where the chat
// column will be. Its bars span the same column as the composer and as the real message rows that replace it: inset by
// the timeline gutter plus ChatCanvas's --chat-lane-inset-start/end (the inline details card) and capped at
// --chat-content-max-width (owner report 2026-12-08: the skeleton sat centred across the whole pane, past the composer).
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { ClientFrame, HostFrame, LogLine } from "../../../../host/wire";
import type { ConnectionState, Transport } from "../../../../host/transport";
import { HostProvider } from "../../../../host/HostProvider";
import { HostClient } from "../../../../host/client";
import { memoryStorage } from "../../../../host/outbox";
import { demoWorld } from "../../../../host/demoWorld";
import { FakeHost, item, line } from "../../../../host/fakeHost";
import { ThreadMode } from "../../../../threads/ThreadMode";
import { DEFAULT_UI } from "../../../../ui-state/uiState";
import { useRightPanelStore } from "../../../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { V1I18n } from "../surfaces";

const BASE_THREAD_ID = "t-billing";
let threadSeq = 0;
const BASE_TIME = Date.parse("2026-12-04T10:00:00.000Z");
const at = (seconds: number) => new Date(BASE_TIME + seconds * 1000).toISOString();

function threadWorld(threadId: string, forked: boolean) {
  const world = demoWorld();
  const baseEntry = world.threads[BASE_THREAD_ID]!;
  const lines: LogLine[] = [];
  let seq = 1;
  for (let turn = 1; turn <= 3; turn += 1) {
    const inputId = "in-" + turn;
    const runId = "run-" + turn;
    lines.push(
      line(seq++, at(turn * 30), { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: "Turn " + turn + ": check the loading skeleton column.", clientRequestId: "req-" + turn }),
      line(seq++, at(turn * 30 + 1), { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
      line(seq++, at(turn * 30 + 10), {
        type: "item.completed",
        runId,
        engineLocator: null,
        item: item(threadId, runId, "msg-" + turn, at(turn * 30 + 10), {
          type: "assistant_message",
          messageId: "am-" + turn,
          text: "Response " + turn + " is long enough to fill the whole width of the chat column so the row lane is easy to measure against the skeleton that stood in for it while the history was loading.",
          streaming: false,
        } as never),
      }),
      line(seq++, at(turn * 30 + 12), { type: "run.finished", runId, outcome: "completed" }),
    );
  }
  world.threads[threadId] = { ...baseEntry, card: { ...baseEntry.card, id: threadId }, lines };
  if (forked) {
    // A fork: the timeline draws a "Forked from" divider above its list, in the same column as the rows.
    const parentId = threadId + "-parent";
    const parentLines = lines.slice(0, 4);
    world.threads[parentId] = { card: { ...baseEntry.card, id: parentId, epoch: world.epoch, appliedSeq: parentLines.at(-1)!.seq }, lines: parentLines };
    world.threads[threadId] = { ...world.threads[threadId]!, card: { ...baseEntry.card, id: threadId, forkedFrom: { threadId: parentId, epoch: world.epoch, seq: parentLines.at(-1)!.seq, runId: "run-1" } } };
  }
  if (threadId !== BASE_THREAD_ID) delete world.threads[BASE_THREAD_ID];
  return world;
}

/** Holds one thread's replay (events and thread_caught_up) until release(), so the skeleton stays up. */
class HeldReplay implements Transport {
  private readonly inner: FakeHost;
  private readonly threadId: string;
  private released = false;
  private frameCbs: Array<(frame: HostFrame) => void> = [];
  private held: HostFrame[] = [];
  constructor(inner: FakeHost, threadId: string) {
    this.inner = inner;
    this.threadId = threadId;
    inner.onFrame((frame) => this.receive(frame));
  }
  get state(): ConnectionState { return this.inner.state; }
  send(frame: ClientFrame) { this.inner.send(frame); }
  onState(cb: (state: ConnectionState) => void) { return this.inner.onState(cb); }
  onFrame(cb: (frame: HostFrame) => void) {
    this.frameCbs.push(cb);
    return () => { this.frameCbs = this.frameCbs.filter((c) => c !== cb); };
  }
  close() { this.inner.close(); }
  release() {
    this.released = true;
    for (const frame of this.held.splice(0)) this.emit(frame);
  }
  private emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  private receive(frame: HostFrame) {
    const replay = !this.released && "threadId" in frame && frame.threadId === this.threadId
      && (frame.type === "thread_event" || frame.type === "thread_event_batch" || frame.type === "thread_caught_up");
    if (replay) this.held.push(frame);
    else this.emit(frame);
  }
}

const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

interface Column { readonly left: number; readonly right: number }

/** The horizontal span the skeleton's bars cover: odd blocks start on the column's left edge, even ones end on its right. */
function skeletonColumn(host: HTMLElement): Column {
  const blocks = [...host.querySelectorAll<HTMLElement>("[data-timeline-replay-skeleton] div[aria-hidden='true']")];
  expect(blocks.length).toBe(3);
  const rects = blocks.map((block) => block.getBoundingClientRect());
  return { left: Math.min(...rects.map((r) => r.left)), right: Math.max(...rects.map((r) => r.right)) };
}

async function shot(name: string, host: HTMLElement) {
  const tag = (import.meta.env as Record<string, string | undefined>).VITE_SKELETON_SHOTS;
  if (!tag) return;
  await page.screenshot({ element: host, path: "../../../../../.vitest/replay-skeleton-" + tag + "/" + name + ".png" });
}

async function checkAlignment(options: { readonly name: string; readonly width: number; readonly height: number; readonly detailsOpen: boolean; readonly forked?: boolean }) {
  const { name, width, height, detailsOpen, forked = false } = options;
  await page.viewport(width, height);
  const threadId = BASE_THREAD_ID + "-skeleton-" + ++threadSeq;
  const ref = rightPanelThreadRef(threadId);
  useRightPanelStore.getState().removeThread(ref);
  useRightPanelStore.getState().setThreadPanelOpen(ref, "inline", detailsOpen);
  useRightPanelStore.getState().setThreadPanelOpen(ref, "popover", false);
  const transport = new HeldReplay(new FakeHost(threadWorld(threadId, forked)), threadId);
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div");
  host.style.cssText = "width:" + width + "px;height:" + height + "px;overflow:hidden";
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => { root.unmount(); client.close(); host.remove(); useRightPanelStore.getState().removeThread(ref); });
  root.render(
    <HostProvider value={{ client, now: () => new Date(BASE_TIME + 600_000), desktop: false, build: null }}>
      <V1I18n>
        <ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} />
      </V1I18n>
    </HostProvider>,
  );

  const composerStack = () => host.querySelector<HTMLElement>("[data-chat-composer-stack='true']");
  await vi.waitFor(() => {
    expect(host.querySelector("[data-timeline-replay-skeleton]")).not.toBeNull();
    expect(composerStack()).not.toBeNull();
    const canvas = host.querySelector<HTMLElement>("[data-chat-canvas]")!;
    const insetEnd = Number.parseFloat(getComputedStyle(canvas).getPropertyValue("--chat-lane-inset-end"));
    if (detailsOpen) {
      expect(host.querySelector("[data-thread-details-panel='inline']")).not.toBeNull();
      expect(insetEnd).toBeGreaterThan(0);
    } else {
      expect(insetEnd || 0).toBe(0);
    }
  }, { timeout: 6000 });
  await document.fonts?.ready;
  await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

  const skeleton = skeletonColumn(host);
  const composer = composerStack()!.getBoundingClientRect();
  await shot(name + "-skeleton", host);
  // The skeleton spans the composer's column, edge for edge.
  expect(Math.abs(skeleton.left - composer.left)).toBeLessThanOrEqual(1);
  expect(Math.abs(skeleton.right - composer.right)).toBeLessThanOrEqual(1);
  // It ends above the composer area.
  const skeletonBox = host.querySelector<HTMLElement>("[data-timeline-replay-skeleton]")!.getBoundingClientRect();
  expect(skeletonBox.bottom).toBeLessThanOrEqual(host.querySelector<HTMLElement>("[data-chat-composer-area]")!.getBoundingClientRect().top + 0.5);

  // The real rows that replace it stand in the same column.
  transport.release();
  await vi.waitFor(() => {
    expect(host.querySelector("[data-timeline-replay-skeleton]")).toBeNull();
    expect(host.querySelectorAll("[data-timeline-row-id] ").length).toBeGreaterThan(0);
  }, { timeout: 6000 });
  await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  const lane = host.querySelector<HTMLElement>(".messages-timeline-row-frame .chat-content-lane")!.getBoundingClientRect();
  await shot(name + "-loaded", host);
  expect(Math.abs(skeleton.left - lane.left)).toBeLessThanOrEqual(1);
  expect(Math.abs(skeleton.right - lane.right)).toBeLessThanOrEqual(1);
  if (forked) {
    // The divider above the list stands in the rows' column too.
    await vi.waitFor(() => expect(host.querySelector("[data-forked-from-divider]")).not.toBeNull(), { timeout: 6000 });
    const divider = host.querySelector<HTMLElement>("[data-forked-from-divider]")!.getBoundingClientRect();
    expect(Math.abs(divider.left - lane.left)).toBeLessThanOrEqual(1);
    expect(Math.abs(divider.right - lane.right)).toBeLessThanOrEqual(1);
  }
}

it("the replay skeleton spans the chat column with the inline details card open (right lane inset)", async () => {
  await checkAlignment({ name: "wide-details-open", width: 1440, height: 900, detailsOpen: true });
});

it("the replay skeleton spans the chat column with the details card closed", async () => {
  await checkAlignment({ name: "wide-details-closed", width: 1440, height: 900, detailsOpen: false });
});

it("the replay skeleton spans the chat column in a narrow pane", async () => {
  await checkAlignment({ name: "narrow", width: 820, height: 760, detailsOpen: false });
});

it("a fork's skeleton and its Forked from divider span the chat column with the details card open", async () => {
  await checkAlignment({ name: "forked-details-open", width: 1440, height: 900, detailsOpen: true, forked: true });
});
