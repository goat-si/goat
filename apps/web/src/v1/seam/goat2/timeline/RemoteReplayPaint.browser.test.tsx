// Screen-level browser test for opening a thread whose history arrives slowly in many batches, as a thread on another
// machine's replay does over the Pen relay (owner P0 2026-12-04: rows appeared in pieces, jumped and re-laid out, and
// the scroll position bounced before the view settled). What a person sees must be: nothing or a skeleton until the
// replay is in, then one paint already at the bottom with the latest turn visible (GOAT 1 parity: v1 ChatView opens
// a thread at its end, apps/web/src/components/chat/useTimelinePositionRestore.ts).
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
import { V1I18n } from "../surfaces";

const THREAD_ID = "t-billing";
const TURNS = 14;
const BASE_TIME = Date.parse("2026-12-04T10:00:00.000Z");
const at = (seconds: number) => new Date(BASE_TIME + seconds * 1000).toISOString();

function longThreadWorld() {
  const world = demoWorld();
  const lines: LogLine[] = [];
  let seq = 1;
  for (let turn = 1; turn <= TURNS; turn += 1) {
    const inputId = `in-${turn}`;
    const runId = `run-${turn}`;
    lines.push(
      line(seq++, at(turn * 30), { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: `Turn ${turn}: please check the remote thread history.`, clientRequestId: `req-${turn}` }),
      line(seq++, at(turn * 30 + 1), { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
      line(seq++, at(turn * 30 + 10), {
        type: "item.completed",
        runId,
        engineLocator: null,
        item: item(THREAD_ID, runId, `msg-${turn}`, at(turn * 30 + 10), {
          type: "assistant_message",
          messageId: `am-${turn}`,
          text: [`Response ${turn} with enough text to take several lines in the timeline.`, "A second paragraph so every turn has real height and the history overflows the viewport."].join("\n\n"),
          streaming: false,
        } as never),
      }),
      line(seq++, at(turn * 30 + 12), { type: "run.finished", runId, outcome: "completed" }),
    );
  }
  world.threads[THREAD_ID] = { ...world.threads[THREAD_ID]!, lines };
  return world;
}

/** Holds one thread's replay and delivers it in `chunks` batches `gapMs` apart, caught_up last: a relay's pace. */
class SlowReplay implements Transport {
  private readonly inner: FakeHost;
  private readonly chunks: number;
  private readonly gapMs: number;
  replayDone = false;
  private frameCbs: Array<(frame: HostFrame) => void> = [];
  private held: HostFrame[] = [];
  private readonly timers: Array<ReturnType<typeof setTimeout>> = [];
  constructor(inner: FakeHost, chunks: number, gapMs: number) {
    this.inner = inner;
    this.chunks = chunks;
    this.gapMs = gapMs;
    inner.onFrame((frame) => this.receive(frame));
  }
  get state(): ConnectionState { return this.inner.state; }
  send(frame: ClientFrame) { this.inner.send(frame); }
  onState(cb: (state: ConnectionState) => void) { return this.inner.onState(cb); }
  onFrame(cb: (frame: HostFrame) => void) {
    this.frameCbs.push(cb);
    return () => { this.frameCbs = this.frameCbs.filter((c) => c !== cb); };
  }
  close() { for (const t of this.timers) clearTimeout(t); this.inner.close(); }
  private emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  private receive(frame: HostFrame) {
    const replay = !this.replayDone && "threadId" in frame && frame.threadId === THREAD_ID
      && (frame.type === "thread_event" || frame.type === "thread_event_batch" || frame.type === "thread_caught_up");
    if (!replay) { this.emit(frame); return; }
    this.held.push(frame);
    if (frame.type !== "thread_caught_up") return;
    const events = this.held.slice(0, -1);
    const size = Math.ceil(events.length / this.chunks);
    for (let i = 0; i < this.chunks; i += 1) {
      const batch = events.slice(i * size, (i + 1) * size);
      this.timers.push(setTimeout(() => { for (const f of batch) this.emit(f); }, (i + 1) * this.gapMs));
    }
    this.timers.push(setTimeout(() => { this.emit(frame); this.replayDone = true; }, (this.chunks + 1) * this.gapMs));
  }
}

interface Sample { readonly replayDone: boolean; readonly rows: number; readonly fromBottom: number; readonly scrollTop: number }

const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

it("a thread whose history arrives in slow batches paints once, already at the bottom, without scroll jumps", async () => {
  await page.viewport(1100, 720);
  const transport = new SlowReplay(new FakeHost(longThreadWorld()), 5, 120);
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div");
  host.style.cssText = "width:1100px;height:720px;overflow:hidden";
  document.body.append(host);
  const root = createRoot(host);
  let sampling = true;
  cleanups.push(() => { sampling = false; root.unmount(); client.close(); host.remove(); });

  const samples: Sample[] = [];
  const sample = () => {
    if (!sampling) return;
    const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll");
    const rows = host.querySelectorAll("[data-timeline-row-id]").length;
    samples.push({
      replayDone: transport.replayDone,
      rows,
      fromBottom: scroller ? scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop : 0,
      scrollTop: scroller?.scrollTop ?? 0,
    });
    requestAnimationFrame(sample);
  };
  requestAnimationFrame(sample);

  root.render(
    <HostProvider value={{ client, now: () => new Date(BASE_TIME + 600_000), desktop: false, build: null }}>
      <V1I18n>
        <ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: THREAD_ID }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} />
      </V1I18n>
    </HostProvider>,
  );

  await vi.waitFor(() => expect(transport.replayDone).toBe(true), { timeout: 6000 });
  await vi.waitFor(() => {
    const last = [...host.querySelectorAll<HTMLElement>("[data-timeline-row-id]")].find((row) => row.textContent?.includes(`Response ${TURNS} `));
    const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll");
    expect(last && scroller).toBeTruthy();
    const box = last!.getBoundingClientRect();
    const view = scroller!.getBoundingClientRect();
    expect(box.bottom).toBeGreaterThan(view.top);
    expect(box.top).toBeLessThan(view.bottom);
  }, { timeout: 4000 });
  // Let a few more frames land so a late re-measure or follow re-arm would show up.
  await new Promise((resolve) => setTimeout(resolve, 300));
  sampling = false;

  const beforeCaughtUp = samples.filter((s) => !s.replayDone);
  expect(beforeCaughtUp.length).toBeGreaterThan(10);
  // Nothing of the half-delivered history is shown: no partial timeline that later jumps.
  expect(beforeCaughtUp.filter((s) => s.rows > 0)).toEqual([]);
  // From the first frame with rows on, the view is at the bottom and never scrolls back up.
  const shown = samples.slice(samples.findIndex((s) => s.rows > 0));
  expect(shown.length).toBeGreaterThan(5);
  expect(shown.filter((s) => s.fromBottom > 2)).toEqual([]);
  for (let i = 1; i < shown.length; i += 1) expect(shown[i]!.scrollTop).toBeGreaterThanOrEqual(shown[i - 1]!.scrollTop - 1);
});
