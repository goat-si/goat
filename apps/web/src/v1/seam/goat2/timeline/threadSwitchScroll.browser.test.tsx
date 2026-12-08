// Owner P0 2026-12-08, with sendBottomScroll.browser.test.tsx: the timeline also rolled up to its top after a thread
// switch. Chromium, the app's styles, ThreadMode and the real list. LegendList (3.3.5) points an end scroll at the
// last row the list had when the scroll began. A running thread whose run finishes while that scroll is still open
// folds the run's work, so the list loses rows and that index falls past the end, where LegendList read the row's
// position as 0 and scrolled to the top. Two scrolls hit it: the opening scroll of a thread switched back to, and the
// Scroll to end pill. patches/@legendapp__list@3.3.5.patch resolves both against the row that is last now.
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { LogLine } from "../../../../host/wire";
import { HostProvider } from "../../../../host/HostProvider";
import { HostClient } from "../../../../host/client";
import { memoryStorage } from "../../../../host/outbox";
import { demoWorld } from "../../../../host/demoWorld";
import { FakeHost, item, line } from "../../../../host/fakeHost";
import { ThreadMode } from "../../../../threads/ThreadMode";
import { DEFAULT_UI, type UiState } from "../../../../ui-state/uiState";
import { V1I18n } from "../surfaces";

vi.setConfig({ testTimeout: 60_000 });

const BASE = Date.parse("2026-12-08T10:00:00.000Z");
const at = (seconds: number) => new Date(BASE + seconds * 1000).toISOString();
const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const frames = async (count: number) => { for (let n = 0; n < count; n += 1) await frame(); };
const A = "t-switch-a";
const B = "t-switch-b";
const LIVE_RUN = B + "-run-30";

/** Thirty turns of four commands and an answer; a running thread leaves its last turn open after its commands. */
function threadLines(threadId: string, running: boolean): LogLine[] {
  const lines: LogLine[] = [];
  let seq = 1;
  for (let turn = 1; turn <= 30; turn += 1) {
    const runId = threadId + "-run-" + turn;
    lines.push(line(seq++, at(turn * 30), { type: "input.accepted", inputId: threadId + "-in-" + turn, from: { kind: "user" }, mode: "followup", text: "Turn " + turn + " question in " + threadId, clientRequestId: threadId + "-req-" + turn }));
    lines.push(line(seq++, at(turn * 30 + 1), { type: "run.started", runId, inputIds: [threadId + "-in-" + turn], generation: 1, engineRef: null }));
    for (let n = 0; n < 4; n += 1) {
      lines.push(line(seq++, at(turn * 30 + 2), { type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, runId + "-cmd-" + n, at(turn * 30 + 2), { type: "command_execution", input: "rg x " + n, title: "rg x " + n, exitCode: 0, outputOmitted: true } as never) }));
    }
    if (running && turn === 30) break;
    lines.push(line(seq++, at(turn * 30 + 10), { type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, runId + "-msg", at(turn * 30 + 10), { type: "assistant_message", messageId: runId + "-am", text: ("Answer " + turn + " for " + threadId + ". ").repeat(30), streaming: false } as never) }));
    lines.push(line(seq++, at(turn * 30 + 12), { type: "run.finished", runId, outcome: "completed" }));
  }
  return lines;
}

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

/** The timeline remembers each thread's position for the page's lifetime, so each test opens its own threads. */
async function mountThreads(open: "a" | "b", a: string, b: string) {
  const liveRun = b + "-run-30";
  await page.viewport(1200, 800);
  const world = demoWorld();
  const base = Object.values(world.threads)[0]!;
  for (const id of Object.keys(world.threads)) delete world.threads[id];
  world.threads[a] = { ...base, card: { ...base.card, id: a, title: "Thread A", status: "idle" }, lines: threadLines(a, false) };
  world.threads[b] = { ...base, card: { ...base.card, id: b, title: "Thread B", status: "running" }, lines: threadLines(b, true) };
  const fake = new FakeHost(world);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div");
  host.style.cssText = "width:1200px;height:800px;overflow:hidden";
  document.body.append(host);
  const root = createRoot(host);
  let setThread: (id: string) => void = () => {};
  function Mounted() {
    const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: "threads", threadId: open === "a" ? a : b });
    setThread = (id) => setUi((old) => ({ ...old, threadId: id }));
    return (
      <HostProvider value={{ client, now: () => new Date(BASE + 3_600_000), desktop: false, build: null }}>
        <V1I18n>
          <ThreadMode ui={ui} setUi={(patch) => setUi((old) => ({ ...old, ...(typeof patch === "function" ? patch(old) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} />
        </V1I18n>
      </HostProvider>
    );
  }
  root.render(<Mounted />);
  cleanups.push(() => { root.unmount(); client.close(); host.remove(); });
  const scroller = () => host.querySelector<HTMLElement>(".messages-timeline-scroll");
  const distanceFromEnd = () => { const s = scroller()!; return s.scrollHeight - s.clientHeight - s.scrollTop; };
  const pill = () => host.querySelector<HTMLButtonElement>("button[data-scroll-to-end]");
  const settledAtEnd = async () => {
    await vi.waitFor(() => {
      expect(scroller()?.dataset.timelineReady).toBe("true");
      expect(distanceFromEnd()).toBeLessThanOrEqual(1);
    }, { timeout: 10_000 });
    await frames(10);
  };
  // The fake host's own append writes a line to the thread's log and to its subscribers, as the host does. Lines are
  // written outside act(), so React commits them on its own schedule as it does for a live socket.
  const writer = fake as unknown as { append: (thread: unknown, event: unknown) => void; world: { threads: Record<string, unknown> } };
  const finishLiveRun = () => {
    writer.append(writer.world.threads[b], { type: "run.finished", runId: liveRun, outcome: "completed" });
  };
  /** Watches every frame until stopped: the lowest scrollTop seen once the list exists. */
  const watchLowest = () => {
    let lowest = Number.POSITIVE_INFINITY;
    let watching = true;
    cleanups.push(() => { watching = false; });
    void (async () => {
      while (watching) {
        await frame();
        const s = scroller();
        if (s) lowest = Math.min(lowest, s.scrollTop);
      }
    })();
    return { stop: () => { watching = false; return lowest; } };
  };
  return { setThread, scroller, distanceFromEnd, pill, settledAtEnd, finishLiveRun, watchLowest };
}

it("a running thread switched back to stays at its end when its run finishes as it opens", async () => {
  await page.viewport(1200, 800);
  const world = demoWorld();
  const base = Object.values(world.threads)[0]!;
  for (const id of Object.keys(world.threads)) delete world.threads[id];
  world.threads[A] = { ...base, card: { ...base.card, id: A, title: "Thread A", status: "idle" }, lines: threadLines(A, false) };
  world.threads[B] = { ...base, card: { ...base.card, id: B, title: "Thread B", status: "running" }, lines: threadLines(B, true) };
  const fake = new FakeHost(world);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div");
  host.style.cssText = "width:1200px;height:800px;overflow:hidden";
  document.body.append(host);
  const root = createRoot(host);
  let setThread!: (id: string) => void;
  function Mounted() {
    const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: "threads", threadId: A });
    setThread = (id) => setUi((old) => ({ ...old, threadId: id }));
    return <HostProvider value={{ client, now: () => new Date(BASE + 3_600_000), desktop: false, build: null }}><V1I18n><ThreadMode ui={ui} setUi={(patch) => setUi((old) => ({ ...old, ...(typeof patch === "function" ? patch(old) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></V1I18n></HostProvider>;
  }
  root.render(<Mounted />);
  let watching = true;
  cleanups.push(() => { watching = false; root.unmount(); client.close(); host.remove(); });
  const scroller = () => host.querySelector<HTMLElement>(".messages-timeline-scroll");
  // Every frame reads the timeline's layout and the pill, as the app's own frame work does.
  const seen: Array<{ readonly top: number; readonly pill: boolean }> = [];
  const look = () => {
    const s = scroller();
    if (s) seen.push({ top: s.scrollTop + 0 * (s.scrollHeight - s.clientHeight), pill: host.querySelector("button[data-scroll-to-end]") !== null });
  };
  void (async () => { while (watching) { await frame(); look(); } })();
  await vi.waitFor(() => expect(scroller()?.dataset.timelineReady).toBe("true"), { timeout: 10_000 });
  for (let n = 0; n < 30; n += 1) await frame();

  // Open B and let its run write a dozen progress notes, one a frame; then go to A and back. The fake host's own
  // append writes each line to the thread's log and to its subscribers outside act(), as a live socket does.
  act(() => setThread(B));
  look();
  const writer = fake as unknown as { append: (thread: unknown, event: unknown) => void; world: { threads: Record<string, unknown> } };
  const threadB = writer.world.threads[B];
  for (let n = 0; n < 12; n += 1) {
    writer.append(threadB, { type: "item.completed", runId: LIVE_RUN, engineLocator: null, item: item(B, LIVE_RUN, "live-" + n, at(5000), { type: "assistant_message", messageId: "live-am-" + n, text: "Live note " + n + ". " + "More text here. ".repeat(20), streaming: false } as never) });
    await frame();
    look();
  }
  act(() => setThread(A));
  for (let n = 0; n < 20; n += 1) await frame();
  look();
  // Back to B: the run finishes in the same task as the switch, before the list's opening scroll has settled, and
  // folds its notes away.
  act(() => setThread(B));
  look();
  const from = seen.length;
  writer.append(threadB, { type: "run.finished", runId: LIVE_RUN, outcome: "completed" });
  look();
  for (let n = 0; n < 30; n += 1) await frame();
  watching = false;
  look();

  const end = scroller()!;
  expect(host.querySelector("button[data-scroll-to-end]")).toBeNull();
  expect(end.scrollHeight - end.clientHeight - end.scrollTop).toBeLessThanOrEqual(2);
  // From the first frame after the finish on, never shown from its top (the jump scrolled to 0) or with the pill.
  const after = seen.slice(from + 2);
  expect(Math.min(...after.map((entry) => entry.top))).toBeGreaterThan(end.scrollHeight / 2);
  expect(after.some((entry) => entry.pill)).toBe(false);
});

it("Scroll to end still reaches the end when the run finishes during its scroll", async () => {
  const view = await mountThreads("b", "t-pill-a", "t-pill-b");
  await view.settledAtEnd();
  const scroller = view.scroller()!;
  // Read history: a wheel up releases follow, then the reader is far above the end.
  scroller.dispatchEvent(new WheelEvent("wheel", { deltaY: -240, bubbles: true }));
  await frames(2);
  scroller.scrollTop = 1000;
  scroller.dispatchEvent(new Event("scroll"));
  await frames(2);
  scroller.dispatchEvent(new Event("scroll"));
  await vi.waitFor(() => expect(view.pill()).not.toBeNull(), { timeout: 3000 });

  const watch = view.watchLowest();
  act(() => view.pill()!.click());
  await frames(2);
  view.finishLiveRun();
  await vi.waitFor(() => expect(view.distanceFromEnd()).toBeLessThanOrEqual(2), { timeout: 5000 });
  await frames(10);
  const lowest = watch.stop();

  expect(view.pill()).toBeNull();
  expect(view.distanceFromEnd()).toBeLessThanOrEqual(2);
  // The scroll went down from where the reader was; it never went to the top.
  expect(lowest).toBeGreaterThanOrEqual(900);
});









