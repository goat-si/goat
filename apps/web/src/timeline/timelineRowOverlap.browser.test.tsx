import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { LegendList, type LegendListRef } from "@legendapp/list/react";
import { MessagesTimeline } from "../components/chat/MessagesTimeline";
import type { TimelineEntry } from "../session-logic";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { demoWorld } from "../host/demoWorld";
import { FakeHost, item, line } from "../host/fakeHost";
import { memoryStorage } from "../host/outbox";
import type { LogLine } from "../host/wire";
import { V1I18n } from "../surfaces";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState";
import { armTimelineRowSkipping, disarmTimelineRowSkipping } from "./rowVisibility";

vi.setConfig({ testTimeout: 45_000 });

const BASE = Date.parse("2026-12-18T10:00:00.000Z");
const at = (seconds: number) => new Date(BASE + seconds * 1000).toISOString();
const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const frames = async (count: number) => {
  for (let n = 0; n < count; n += 1) await frame();
};

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

const KOREAN_MARKDOWN = [
  "1. 탈(脫) T3 컴포저 컨트롤 & 인터랙션 개선",
  "",
  "- 컴포저 하단 컨트롤의 모델·노력도·트레이트 선택기를 재설계하여 한눈에 상태를 확인할 수 있게 정리했습니다.",
  "- 단축키와 포커스 링을 WCAG AA 기준으로 통일했고, 다크/라이트 6개 팔레트 대비를 검증했습니다.",
  "",
  "2. 인라인 아티팩트 및 하위 스레드 카드 레이아웃",
  "",
  "- 실행 중 생성된 하위 스레드(`Wave 5C`)와 아티팩트(`GOAT 2 Composer Controls`)를 턴 하단에 깔끔하게 배치했습니다.",
  "- 긴 마크다운 답변과 카드 사이에 겹침 없이 자연스러운 간격이 유지되어야 합니다.",
  "",
  "3. 검증 및 후속 작업",
  "",
  "- Chromium 브라우저 테스트와 @2x 스크린샷 증거를 통해 레이아웃 안정성을 확인했습니다.",
].join("\n");

/** Computes effective opacity of an element by multiplying computed opacity across ancestors up to stopAt. */
function effectiveOpacity(el: HTMLElement | null, stopAt: HTMLElement): number {
  let node: HTMLElement | null = el;
  let opacity = 1;
  while (node && node !== stopAt) {
    const val = Number.parseFloat(getComputedStyle(node).opacity);
    if (Number.isFinite(val)) opacity *= val;
    if (opacity === 0) return 0;
    node = node.parentElement;
  }
  return opacity;
}

interface FrameGeometrySnapshot {
  readonly opacity: number;
  readonly scrollTop: number;
  readonly visibleCount: number;
  readonly maxOverlap: number;
  readonly worstPair: string;
}

function measureTimelineGeometry(host: HTMLElement): FrameGeometrySnapshot {
  const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll");
  if (!scroller) {
    return { opacity: 0, scrollTop: -1, visibleCount: 0, maxOverlap: 0, worstPair: "" };
  }
  const inner = scroller.querySelector<HTMLElement>('div[style*="position: relative"]');
  const opacity = effectiveOpacity(inner ?? scroller, host);
  const sRect = scroller.getBoundingClientRect();
  const rows = Array.from(scroller.querySelectorAll<HTMLElement>(".messages-timeline-row-frame"))
    .map((el) => ({
      el,
      rect: el.getBoundingClientRect(),
      text: (el.textContent ?? "").slice(0, 28).replace(/\s+/g, " "),
    }))
    .filter((r) => r.rect.height > 0 && r.rect.bottom > sRect.top && r.rect.top < sRect.bottom)
    .sort((a, b) => a.rect.top - b.rect.top);
  let maxOverlap = 0;
  let worstPair = "";
  for (let i = 0; i < rows.length - 1; i += 1) {
    const a = rows[i]!;
    const b = rows[i + 1]!;
    const overlap = Math.round(a.rect.bottom - b.rect.top);
    if (overlap > maxOverlap) {
      maxOverlap = overlap;
      worstPair = `[${i}]"${a.text}"(b=${Math.round(a.rect.bottom)}) vs [${i + 1}]"${b.text}"(t=${Math.round(b.rect.top)})`;
    }
  }
  return {
    opacity,
    scrollTop: Math.round(scroller.scrollTop),
    visibleCount: rows.length,
    maxOverlap,
    worstPair,
  };
}

function makeLongThreadLines(threadId: string, turns = 18): LogLine[] {
  const lines: LogLine[] = [];
  let seq = 1;
  for (let turn = 1; turn <= turns; turn += 1) {
    const runId = `${threadId}-run-${turn}`;
    lines.push(
      line(seq++, at(turn * 30), {
        type: "input.accepted",
        inputId: `${threadId}-in-${turn}`,
        from: { kind: "user" },
        mode: "followup",
        text: `Turn ${turn} 질문 (${threadId})`,
        clientRequestId: `${threadId}-req-${turn}`,
      }),
    );
    lines.push(
      line(seq++, at(turn * 30 + 1), {
        type: "run.started",
        runId,
        inputIds: [`${threadId}-in-${turn}`],
        generation: 1,
        engineRef: null,
      }),
    );
    lines.push(
      line(seq++, at(turn * 30 + 10), {
        type: "item.completed",
        runId,
        engineLocator: null,
        item: item(threadId, runId, `${runId}-msg`, at(turn * 30 + 10), {
          type: "assistant_message",
          messageId: `${runId}-am`,
          text: `### Turn ${turn} (${threadId})\n\n${KOREAN_MARKDOWN}`,
          streaming: false,
        } as never),
      }),
    );
    lines.push(line(seq++, at(turn * 30 + 12), { type: "run.finished", runId, outcome: "completed" }));
  }
  return lines;
}

function makeTimelineEntries(prefix: string, count: number): TimelineEntry[] {
  const entries: TimelineEntry[] = [];
  for (let i = 1; i <= count; i += 1) {
    entries.push({
      id: `${prefix}-u-${i}`,
      kind: "message",
      createdAt: at(i * 20),
      message: {
        id: `${prefix}-u-${i}` as never,
        role: "user",
        text: `Turn ${i} user prompt in ${prefix}`,
        runId: null,
        createdAt: at(i * 20),
        updatedAt: at(i * 20),
        streaming: false,
      },
    });
    entries.push({
      id: `${prefix}-a-${i}`,
      kind: "message",
      createdAt: at(i * 20 + 5),
      message: {
        id: `${prefix}-a-${i}` as never,
        role: "assistant",
        text: `### Turn ${i} (${prefix})\n\n${KOREAN_MARKDOWN}`,
        runId: null,
        createdAt: at(i * 20 + 5),
        updatedAt: at(i * 20 + 5),
        streaming: false,
      },
    });
  }
  return entries;
}

describe("Wave 5D timeline row overlap & thread-switch regressions", () => {
  it("repairs RO-quiescent permanent overlap after transient pre-paint height collapse (30 frames, zero input)", async () => {
    await page.viewport(1000, 700);
    const host = document.createElement("div");
    host.style.cssText = "width:800px;height:650px;overflow:hidden;";
    document.body.append(host);
    const root = createRoot(host);

    type RowItem = { id: string; height: number; rev: number };
    let setState!: (fn: (s: { rows: RowItem[] }) => { rows: RowItem[] }) => void;
    const listRefBox: { current: LegendListRef | null } = { current: null };

    function TestList() {
      const [state, setS] = useState<{ rows: RowItem[] }>({
        rows: [
          { id: "u1", height: 60, rev: 0 },
          { id: "a1", height: 420, rev: 0 },
          { id: "thread-cards", height: 64, rev: 0 },
          { id: "artifact-cards", height: 64, rev: 0 },
        ],
      });
      setState = setS;
      return (
        <div style={{ height: 650, width: 800 }} data-timeline-row-skip="">
          <LegendList
            ref={(l) => {
              listRefBox.current = l;
            }}
            data={state.rows}
            keyExtractor={(item) => item.id}
            estimatedItemSize={90}
            initialScrollAtEnd={false}
            maintainScrollAtEnd={false}
            maintainVisibleContentPosition={{ data: true, size: true }}
            style={{ height: 650, width: 800, overflowY: "auto" }}
            className="messages-timeline-scroll"
            renderItem={({ item }) => (
              <div className="messages-timeline-row-frame" data-row-id={item.id} ref={armTimelineRowSkipping}>
                <div style={{ height: item.height, border: "1px solid gray" }}>
                  Row {item.id} h={item.height} r={item.rev}
                </div>
              </div>
            )}
          />
        </div>
      );
    }

    root.render(<TestList />);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });
    await frames(10);

    // ResizeObserver has already reported 422px for a1. Simulate a transient pre-paint collapse to 90px
    // during measureContainersInLayoutEffect, then restore to 420px before paint so RO emits nothing.
    const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    const a1Frame = scroller.querySelector<HTMLElement>('[data-row-id="a1"]')!;
    const a1Inner = a1Frame.firstElementChild as HTMLElement;
    a1Inner.style.height = "90px";
    flushSync(() => {
      setState((s) => ({
        rows: s.rows.map((r) => (r.id === "a1" ? { ...r, rev: 1 } : r)),
      }));
    });
    a1Inner.style.height = "420px";

    await frames(30);
    const rA = scroller.querySelector<HTMLElement>('[data-row-id="a1"]')!.getBoundingClientRect();
    const rT = scroller.querySelector<HTMLElement>('[data-row-id="thread-cards"]')!.getBoundingClientRect();
    const rArt = scroller.querySelector<HTMLElement>('[data-row-id="artifact-cards"]')!.getBoundingClientRect();
    expect(Math.round(rA.bottom - rT.top)).toBeLessThanOrEqual(1);
    expect(Math.round(rT.bottom - rArt.top)).toBeLessThanOrEqual(1);
    expect(listRefBox.current?.getState().sizeAtIndex(1)).toBeGreaterThanOrEqual(420);
  });

  it("never overlaps or collapses assistant markdown with appended thread-cards and artifact-cards on frame 0 under mvcpAnchorLock", async () => {
    await page.viewport(1000, 750);
    const host = document.createElement("div");
    host.style.cssText = "width:800px;height:700px;overflow:hidden;";
    document.body.append(host);
    const root = createRoot(host);

    type RowItem = { id: string; height: number; label: string };
    let setState!: (fn: (s: RowItem[]) => RowItem[]) => void;

    function TestList() {
      const [rows, setRows] = useState<RowItem[]>([
        { id: "u1", height: 56, label: "User prompt" },
      ]);
      setState = setRows;
      return (
        <div style={{ height: 700, width: 800 }} data-timeline-row-skip="">
          <LegendList
            data={rows}
            keyExtractor={(item) => item.id}
            estimatedItemSize={90}
            initialScrollAtEnd={false}
            maintainScrollAtEnd={false}
            maintainVisibleContentPosition={{ data: true, size: true }}
            style={{ height: 700, width: 800, overflowY: "auto" }}
            className="messages-timeline-scroll"
            renderItem={({ item }) => (
              <div className="messages-timeline-row-frame" data-row-id={item.id} ref={armTimelineRowSkipping}>
                <div style={{ height: item.height, background: "#fff", border: "1px solid #ccc" }}>{item.label}</div>
              </div>
            )}
          />
        </div>
      );
    }

    root.render(<TestList />);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });
    await frames(8);

    // Append a tall assistant message (420px) + Wave 5C thread-cards + artifact-cards in one commit under mvcpAnchorLock.
    flushSync(() => {
      setState((prev) => [
        ...prev,
        { id: "a1", height: 420, label: KOREAN_MARKDOWN },
        { id: "thread-cards", height: 72, label: "Wave 5C — Started in this turn" },
        { id: "artifact-cards", height: 72, label: "GOAT 2 Composer Controls" },
      ]);
    });

    // Frame 0 (immediate post-commit, before any rAF): zero overlap and full 420px height!
    const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    const a1Rect0 = scroller.querySelector<HTMLElement>('[data-row-id="a1"]')!.getBoundingClientRect();
    expect(Math.round(a1Rect0.height)).toBeGreaterThanOrEqual(420);
    const snap0 = measureTimelineGeometry(host);
    expect(snap0.visibleCount).toBe(4);
    expect(snap0.maxOverlap, `frame-0 overlap ${snap0.worstPair}`).toBeLessThanOrEqual(1);

    await frames(15);
    const snapSettled = measureTimelineGeometry(host);
    expect(snapSettled.visibleCount).toBe(4);
    expect(snapSettled.maxOverlap).toBeLessThanOrEqual(1);
  });

  it("LIVE->FINAL assistant row disarm/rearm expands to full height without collapsing or overlapping appended cards", async () => {
    await page.viewport(1000, 750);
    const host = document.createElement("div");
    host.style.cssText = "width:800px;height:700px;overflow:hidden;";
    document.body.append(host);
    const root = createRoot(host);

    type RowItem = { id: string; height: number; live: boolean; label: string };
    let setState!: (fn: (s: RowItem[]) => RowItem[]) => void;

    function TestList() {
      const [rows, setRows] = useState<RowItem[]>([
        { id: "u1", height: 56, live: false, label: "User prompt" },
        { id: "a1", height: 90, live: true, label: "1. 탈(脫) T3 컴포저 컨트롤..." },
      ]);
      setState = setRows;
      return (
        <div style={{ height: 700, width: 800 }} data-timeline-row-skip="">
          <LegendList
            data={rows}
            keyExtractor={(item) => item.id}
            estimatedItemSize={90}
            initialScrollAtEnd={false}
            maintainScrollAtEnd={false}
            maintainVisibleContentPosition={{ data: true, size: true }}
            style={{ height: 700, width: 800, overflowY: "auto" }}
            className="messages-timeline-scroll"
            renderItem={({ item }) => (
              <div
                className="messages-timeline-row-frame"
                data-row-id={item.id}
                data-row-live={item.live ? "" : undefined}
                ref={item.live ? disarmTimelineRowSkipping : armTimelineRowSkipping}
              >
                <div style={{ height: item.height, background: "#fff", border: "1px solid #ccc" }}>{item.label}</div>
              </div>
            )}
          />
        </div>
      );
    }

    root.render(<TestList />);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });
    await frames(8);

    const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    // While live, data-row-laid-out must remain disarmed.
    expect(scroller.querySelector<HTMLElement>('[data-row-id="a1"]')!.hasAttribute("data-row-laid-out")).toBe(false);

    flushSync(() => {
      setState(() => [
        { id: "u1", height: 56, live: false, label: "User prompt" },
        { id: "a1", height: 420, live: false, label: KOREAN_MARKDOWN },
        { id: "thread-cards", height: 72, live: false, label: "Wave 5C — Started in this turn" },
        { id: "artifact-cards", height: 72, live: false, label: "GOAT 2 Composer Controls" },
      ]);
    });

    const a1Rect0 = scroller.querySelector<HTMLElement>('[data-row-id="a1"]')!.getBoundingClientRect();
    expect(Math.round(a1Rect0.height)).toBeGreaterThanOrEqual(420);
    const snap0 = measureTimelineGeometry(host);
    expect(snap0.maxOverlap, `LIVE->FINAL frame-0 overlap ${snap0.worstPair}`).toBeLessThanOrEqual(1);

    await frames(15);
    const snapSettled = measureTimelineGeometry(host);
    expect(snapSettled.visibleCount).toBe(4);
    expect(snapSettled.maxOverlap).toBeLessThanOrEqual(1);
    expect(scroller.querySelector<HTMLElement>('[data-row-id="a1"]')!.hasAttribute("data-row-laid-out")).toBe(true);
  });

  it("shrinking a row outside MVCP mode while content-visibility:auto arms does not leave a permanent oversized gap", async () => {
    await page.viewport(1000, 700);
    const host = document.createElement("div");
    host.style.cssText = "width:800px;height:650px;overflow:hidden;";
    document.body.append(host);
    const root = createRoot(host);

    type RowItem = { id: string; height: number };
    let setRows!: (fn: (s: RowItem[]) => RowItem[]) => void;

    function TestList() {
      const [rows, setR] = useState<RowItem[]>([
        { id: "u1", height: 60 },
        { id: "a1", height: 420 },
        { id: "next-card", height: 64 },
      ]);
      setRows = setR;
      return (
        <div style={{ height: 650, width: 800 }} data-timeline-row-skip="">
          <LegendList
            data={rows}
            keyExtractor={(item) => item.id}
            estimatedItemSize={90}
            initialScrollAtEnd={false}
            maintainScrollAtEnd={false}
            maintainVisibleContentPosition={false}
            style={{ height: 650, width: 800, overflowY: "auto" }}
            className="messages-timeline-scroll"
            renderItem={({ item }) => (
              <div className="messages-timeline-row-frame" data-row-id={item.id} ref={armTimelineRowSkipping}>
                <div style={{ height: item.height, border: "1px solid #ccc" }}>{item.id}</div>
              </div>
            )}
          />
        </div>
      );
    }

    root.render(<TestList />);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });
    await frames(10);

    // Shrink a1 outside MVCP active mode (triggers scheduleWebShrinkMeasurement)
    setRows(() => [
      { id: "u1", height: 60 },
      { id: "a1", height: 120 },
      { id: "next-card", height: 64 },
    ]);
    await frames(20);

    const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    const rA = scroller.querySelector<HTMLElement>('[data-row-id="a1"]')!.getBoundingClientRect();
    const rNext = scroller.querySelector<HTMLElement>('[data-row-id="next-card"]')!.getBoundingClientRect();
    expect(Math.abs(Math.round(rNext.top - rA.bottom))).toBeLessThanOrEqual(2);
  });

  it("keyed ThreadMode switch to a middle-restored thread never paints an unmasked scrollTop=0 flash or overlapping rows", async () => {
    await page.viewport(1200, 800);
    const world = demoWorld();
    const base = Object.values(world.threads)[0]!;
    for (const id of Object.keys(world.threads)) delete world.threads[id];
    const tA = "t-wave5d-a";
    const tB = "t-wave5d-b";
    world.threads[tA] = { ...base, card: { ...base.card, id: tA, title: "Thread A", status: "idle" }, lines: makeLongThreadLines(tA, 20) };
    world.threads[tB] = { ...base, card: { ...base.card, id: tB, title: "Thread B", status: "idle" }, lines: makeLongThreadLines(tB, 20) };
    const fake = new FakeHost(world);
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
    const host = document.createElement("div");
    host.style.cssText = "width:1200px;height:800px;overflow:hidden";
    document.body.append(host);
    const root = createRoot(host);
    let setThread!: (id: string) => void;
    function Mounted() {
      const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: "threads", threadId: tA });
      setThread = (id) => setUi((old) => ({ ...old, threadId: id }));
      return (
        <HostProvider value={{ client, now: () => new Date(BASE + 3_600_000), desktop: false, build: null }}>
          <V1I18n>
            <ThreadMode
              ui={ui}
              setUi={(patch) => setUi((old) => ({ ...old, ...(typeof patch === "function" ? patch(old) : patch) }))}
              rail={null}
              lights={null}
              stamp={null}
              toggleSidebar={() => {}}
            />
          </V1I18n>
        </HostProvider>
      );
    }
    root.render(<Mounted />);
    cleanups.push(() => {
      root.unmount();
      client.close();
      host.remove();
    });
    await vi.waitFor(
      () => expect(host.querySelector<HTMLElement>(".messages-timeline-scroll")?.dataset.timelineReady).toBe("true"),
      { timeout: 10_000 },
    );
    await frames(10);

    // Open B at end first and assert keyed at-end switch stays overlap-free and lands at end
    const atEndSnaps: FrameGeometrySnapshot[] = [];
    act(() => setThread(tB));
    atEndSnaps.push(measureTimelineGeometry(host));
    for (let f = 1; f <= 12; f += 1) {
      await frame();
      atEndSnaps.push(measureTimelineGeometry(host));
    }
    for (const snap of atEndSnaps) {
      if (snap.opacity > 0 && snap.visibleCount > 0) {
        expect(snap.maxOverlap, `at-end overlap ${snap.worstPair}`).toBeLessThanOrEqual(1);
      }
    }
    await vi.waitFor(
      () => expect(host.querySelector<HTMLElement>(".messages-timeline-scroll")?.dataset.timelineReady).toBe("true"),
      { timeout: 10_000 },
    );
    await frames(6);
    const scrollerB = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    expect(scrollerB.scrollHeight - scrollerB.clientHeight - scrollerB.scrollTop).toBeLessThanOrEqual(4);
    const targetMid = Math.round(scrollerB.scrollHeight * 0.45);
    scrollerB.scrollTop = targetMid;
    scrollerB.dispatchEvent(new Event("scroll"));
    await frames(8);
    // Capture the visible middle row text at the top of the viewport before leaving B
    const sRectBefore = scrollerB.getBoundingClientRect();
    const savedRowBefore = Array.from(scrollerB.querySelectorAll<HTMLElement>(".messages-timeline-row-frame"))
      .map((el) => ({ rect: el.getBoundingClientRect(), text: (el.textContent ?? "").trim() }))
      .filter((r) => r.rect.bottom > sRectBefore.top + 8 && r.rect.top < sRectBefore.bottom)
      .sort((a, b) => a.rect.top - b.rect.top)[0];
    expect(savedRowBefore).toBeDefined();
    const savedTurnMatch = savedRowBefore!.text.match(/Turn \d+/);
    expect(savedTurnMatch).not.toBeNull();

    // Switch B -> A, settle, then A -> B and inspect every frame f0..f15
    act(() => setThread(tA));
    await frames(12);

    const snapshots: FrameGeometrySnapshot[] = [];
    act(() => setThread(tB));
    snapshots.push(measureTimelineGeometry(host));
    for (let f = 1; f <= 15; f += 1) {
      await frame();
      snapshots.push(measureTimelineGeometry(host));
    }

    // Must never paint visible at scrollTop === 0 or with overlapping rows, and must restore the saved middle turn (not top or bottom)
    for (const snap of snapshots) {
      if (snap.opacity > 0 && snap.visibleCount > 0) {
        expect(snap.maxOverlap, `visible overlap ${snap.worstPair}`).toBeLessThanOrEqual(1);
        expect(snap.scrollTop).toBeGreaterThan(500);
      }
    }
    const finalSnap = snapshots[snapshots.length - 1]!;
    expect(finalSnap.opacity).toBe(1);
    const scrollerBAfter = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    // Must not have jumped to the bottom (remembered middle stays well above the end)
    expect(scrollerBAfter.scrollHeight - scrollerBAfter.clientHeight - scrollerBAfter.scrollTop).toBeGreaterThan(500);
    const sRectAfter = scrollerBAfter.getBoundingClientRect();
    const visibleTextsAfter = Array.from(scrollerBAfter.querySelectorAll<HTMLElement>(".messages-timeline-row-frame"))
      .filter((el) => {
        const r = el.getBoundingClientRect();
        return r.bottom > sRectAfter.top && r.top < sRectAfter.bottom;
      })
      .map((el) => el.textContent ?? "")
      .join("\n");
    expect(visibleTextsAfter).toContain(savedTurnMatch![0]);
  });

  it("keyed ThreadMode switch to a middle-restored thread stays masked across a >250ms first-frame stall until scrollTop restores", async () => {
    await page.viewport(1200, 800);
    const world = demoWorld();
    const base = Object.values(world.threads)[0]!;
    for (const id of Object.keys(world.threads)) delete world.threads[id];
    const tA = "t-wave5d-slow-a";
    const tB = "t-wave5d-slow-b";
    world.threads[tA] = { ...base, card: { ...base.card, id: tA, title: "Slow Thread A", status: "idle" }, lines: makeLongThreadLines(tA, 20) };
    world.threads[tB] = { ...base, card: { ...base.card, id: tB, title: "Slow Thread B", status: "idle" }, lines: makeLongThreadLines(tB, 20) };
    const fake = new FakeHost(world);
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
    const host = document.createElement("div");
    host.style.cssText = "width:1200px;height:800px;overflow:hidden";
    document.body.append(host);
    const root = createRoot(host);
    let setThread!: (id: string) => void;
    function Mounted() {
      const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: "threads", threadId: tA });
      setThread = (id) => setUi((old) => ({ ...old, threadId: id }));
      return (
        <HostProvider value={{ client, now: () => new Date(BASE + 3_600_000), desktop: false, build: null }}>
          <V1I18n>
            <ThreadMode
              ui={ui}
              setUi={(patch) => setUi((old) => ({ ...old, ...(typeof patch === "function" ? patch(old) : patch) }))}
              rail={null}
              lights={null}
              stamp={null}
              toggleSidebar={() => {}}
            />
          </V1I18n>
        </HostProvider>
      );
    }
    root.render(<Mounted />);
    cleanups.push(() => {
      vi.useRealTimers();
      root.unmount();
      client.close();
      host.remove();
    });
    await vi.waitFor(
      () => expect(host.querySelector<HTMLElement>(".messages-timeline-scroll")?.dataset.timelineReady).toBe("true"),
      { timeout: 10_000 },
    );
    await frames(8);

    act(() => setThread(tB));
    await vi.waitFor(
      () => expect(host.querySelector<HTMLElement>(".messages-timeline-scroll")?.dataset.timelineReady).toBe("true"),
      { timeout: 10_000 },
    );
    await frames(6);
    const scrollerB = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    scrollerB.scrollTop = Math.round(scrollerB.scrollHeight * 0.45);
    scrollerB.dispatchEvent(new Event("scroll"));
    await frames(8);
    const sRectBefore = scrollerB.getBoundingClientRect();
    const savedRowBefore = Array.from(scrollerB.querySelectorAll<HTMLElement>(".messages-timeline-row-frame"))
      .map((el) => ({ rect: el.getBoundingClientRect(), text: (el.textContent ?? "").trim() }))
      .filter((r) => r.rect.bottom > sRectBefore.top + 8 && r.rect.top < sRectBefore.bottom)
      .sort((a, b) => a.rect.top - b.rect.top)[0];
    expect(savedRowBefore).toBeDefined();
    const savedTurnMatch = savedRowBefore!.text.match(/Turn \d+/);
    expect(savedTurnMatch).not.toBeNull();

    act(() => setThread(tA));
    await frames(10);

    // Simulate a loaded CPU where mounting B + the first frame exceeds 250ms wall-clock
    // before LegendList's 2-frame runWhenReady executes scrollToIndex.
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance", "Date"] });
    const snapshots: FrameGeometrySnapshot[] = [];
    act(() => setThread(tB));
    snapshots.push(measureTimelineGeometry(host));
    act(() => {
      vi.advanceTimersByTime(300);
    });
    snapshots.push(measureTimelineGeometry(host));
    vi.useRealTimers();
    for (let f = 1; f <= 15; f += 1) {
      await frame();
      snapshots.push(measureTimelineGeometry(host));
    }
    for (const snap of snapshots) {
      if (snap.opacity > 0 && snap.visibleCount > 0) {
        expect(snap.maxOverlap, `visible overlap ${snap.worstPair}`).toBeLessThanOrEqual(1);
        expect(snap.scrollTop).toBeGreaterThan(500);
      }
    }
    expect(snapshots[snapshots.length - 1]!.opacity).toBe(1);
    const scrollerBAfter = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    expect(scrollerBAfter.scrollHeight - scrollerBAfter.clientHeight - scrollerBAfter.scrollTop).toBeGreaterThan(500);
    const sRectAfter = scrollerBAfter.getBoundingClientRect();
    const visibleTextsAfter = Array.from(scrollerBAfter.querySelectorAll<HTMLElement>(".messages-timeline-row-frame"))
      .filter((el) => {
        const r = el.getBoundingClientRect();
        return r.bottom > sRectAfter.top && r.top < sRectAfter.bottom;
      })
      .map((el) => el.textContent ?? "")
      .join("\n");
    expect(visibleTextsAfter).toContain(savedTurnMatch![0]);
  });

  it("in-place MessagesTimeline thread switch (A->B->A) never paints visible overlapping rows or stale scroll, and empty/BotChat/wheel-cancel stay safe", async () => {
    await page.viewport(1100, 750);
    const world = demoWorld();
    const fake = new FakeHost(world);
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
    const host = document.createElement("div");
    host.style.cssText = "width:1000px;height:700px;overflow:hidden";
    document.body.append(host);
    const root = createRoot(host);

    const entriesA = makeTimelineEntries("inplace-a", 12);
    const entriesB = makeTimelineEntries("inplace-b", 12);
    let loadOlderClicks = 0;

    type HarnessState = {
      key: string;
      entries: TimelineEntry[];
      showHistory?: boolean;
    };
    let setHarness!: (s: HarnessState) => void;

    function Harness() {
      const listRef = useRef<LegendListRef | null>(null);
      const [state, setS] = useState<HarnessState>({ key: "t-inplace-a", entries: entriesA });
      setHarness = setS;
      return (
        <HostProvider value={{ client, now: () => new Date(BASE + 3_600_000), desktop: false, build: null }}>
          <V1I18n>
            <div data-v1="" style={{ height: 700, width: 1000 }}>
              <MessagesTimeline
                listRef={listRef}
                routeThreadKey={state.key}
                displayThreadKey={state.key}
                timelineEntries={state.entries}
                turnDiffSummaries={[]}
                activeTurnInProgress={false}
                emptyPlaceholderInset={0}
                isWorking={false}
                latestRun={null}
                runningRunId={null}
                runlessWorkActive={false}
                runs={[]}
                onOpenThread={() => {}}
                onRollbackCheckpoint={() => {}}
                supportsConversationRollback={false}
                onRevertToTurnCount={() => {}}
                isRevertingCheckpoint={false}
                onImageExpand={() => {}}
                activeThreadEnvironmentId={"local" as never}
                markdownCwd={undefined}
                resolvedTheme="light"
                timestampFormat="24-hour"
                workspaceRoot={undefined}
                anchorMessageId={null}
                onAnchorReady={() => {}}
                onAnchorSizeChanged={() => {}}
                contentInsetEndAdjustment={0}
                onIsAtEndChange={() => {}}
                liveFollowEnabled={true}
                parentThreadLink={
                  state.showHistory
                    ? { threadId: "parent-1" as never, title: "Parent thread" }
                    : null
                }
                footer={state.showHistory ? <div data-testid="empty-footer">Footer ready</div> : null}
                historyControls={
                  state.showHistory
                    ? {
                        hasMoreHistory: true,
                        loading: false,
                        error: null,
                        onLoadEarlier: () => {
                          loadOlderClicks += 1;
                        },
                      }
                    : undefined
                }
              />
            </div>
          </V1I18n>
        </HostProvider>
      );
    }

    root.render(<Harness />);
    cleanups.push(() => {
      root.unmount();
      client.close();
      host.remove();
    });
    await frames(12);

    // 1. In-place switch A -> B: mask engages on f0, zero visible overlaps, lands visible at bottom of B
    const abSnaps: FrameGeometrySnapshot[] = [];
    flushSync(() => setHarness({ key: "t-inplace-b", entries: entriesB }));
    abSnaps.push(measureTimelineGeometry(host));
    expect(abSnaps[0]!.opacity).toBe(0);
    for (let f = 1; f <= 15; f += 1) {
      await frame();
      abSnaps.push(measureTimelineGeometry(host));
    }
    for (const snap of abSnaps) {
      if (snap.opacity > 0 && snap.visibleCount > 0) {
        expect(snap.maxOverlap, `A->B visible overlap ${snap.worstPair}`).toBeLessThanOrEqual(1);
      }
    }
    expect(abSnaps[abSnaps.length - 1]!.opacity).toBe(1);
    const scrollerAfterB = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    expect(scrollerAfterB.scrollHeight - scrollerAfterB.clientHeight - scrollerAfterB.scrollTop).toBeLessThanOrEqual(10);

    // 2. BotChat-style in-place identity upgrade with IDENTICAL rows: must NOT blink opacity-0!
    flushSync(() => setHarness({ key: "t-inplace-b@mac", entries: entriesB }));
    const botUpgradeSnap = measureTimelineGeometry(host);
    expect(botUpgradeSnap.opacity).toBe(1);
    await frames(6);

    // 3. Empty thread with parentThreadLink + historyControls + footer: must NEVER be hidden and must remain clickable!
    flushSync(() => setHarness({ key: "t-inplace-empty", entries: [], showHistory: true }));
    const emptyScroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    expect(effectiveOpacity(emptyScroller, host)).toBe(1);
    expect(host.querySelector('[data-testid="empty-footer"]')).not.toBeNull();
    const loadOlderBtn = host.querySelector<HTMLButtonElement>('[data-timeline-history="idle"] button');
    expect(loadOlderBtn).not.toBeNull();
    loadOlderBtn!.click();
    expect(loadOlderClicks).toBe(1);

    // 4. Return to A (A->B->empty->A): mask engages again on f0 and settles visible with zero overlap
    const retSnaps: FrameGeometrySnapshot[] = [];
    flushSync(() => setHarness({ key: "t-inplace-a", entries: entriesA }));
    retSnaps.push(measureTimelineGeometry(host));
    expect(retSnaps[0]!.opacity).toBe(0);
    for (let f = 1; f <= 15; f += 1) {
      await frame();
      retSnaps.push(measureTimelineGeometry(host));
    }
    for (const snap of retSnaps) {
      if (snap.opacity > 0 && snap.visibleCount > 0) {
        expect(snap.maxOverlap, `return->A visible overlap ${snap.worstPair}`).toBeLessThanOrEqual(1);
      }
    }
    expect(retSnaps[retSnaps.length - 1]!.opacity).toBe(1);

    // 5. Wheel event during masked restore cancels immediately and reveals visible
    const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    scroller.scrollTop = 1000;
    scroller.dispatchEvent(new Event("scroll"));
    await frames(6);
    flushSync(() => setHarness({ key: "t-inplace-b", entries: entriesB }));
    await frames(10);
    flushSync(() => setHarness({ key: "t-inplace-a", entries: entriesA }));
    expect(effectiveOpacity(scroller, host)).toBe(0);
    // Immediately wheel on scroll node to cancel restore
    scroller.dispatchEvent(new WheelEvent("wheel", { deltaY: -40, bubbles: true, cancelable: true }));
    await frames(3);
    expect(effectiveOpacity(scroller, host)).toBe(1);
  });

  it("switching into a continuously streaming running thread reveals within the bounded fail-open ceiling", async () => {
    await page.viewport(1100, 750);
    const world = demoWorld();
    const fake = new FakeHost(world);
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
    const host = document.createElement("div");
    host.style.cssText = "width:1000px;height:700px;overflow:hidden";
    document.body.append(host);
    const root = createRoot(host);

    const entriesA = makeTimelineEntries("stream-a", 10);
    const baseB = makeTimelineEntries("stream-b", 10);
    let setHarness!: (s: { key: string; entries: TimelineEntry[]; working: boolean }) => void;

    function Harness() {
      const listRef = useRef<LegendListRef | null>(null);
      const [state, setS] = useState({ key: "t-stream-a", entries: entriesA, working: false });
      setHarness = setS;
      return (
        <HostProvider value={{ client, now: () => new Date(BASE + 3_600_000), desktop: false, build: null }}>
          <V1I18n>
            <div data-v1="" style={{ height: 700, width: 1000 }}>
              <MessagesTimeline
                listRef={listRef}
                routeThreadKey={state.key}
                displayThreadKey={state.key}
                timelineEntries={state.entries}
                turnDiffSummaries={[]}
                activeTurnInProgress={state.working}
                emptyPlaceholderInset={0}
                isWorking={state.working}
                latestRun={null}
                runningRunId={null}
                runlessWorkActive={false}
                runs={[]}
                onOpenThread={() => {}}
                onRollbackCheckpoint={() => {}}
                supportsConversationRollback={false}
                onRevertToTurnCount={() => {}}
                isRevertingCheckpoint={false}
                onImageExpand={() => {}}
                activeThreadEnvironmentId={"local" as never}
                markdownCwd={undefined}
                resolvedTheme="light"
                timestampFormat="24-hour"
                workspaceRoot={undefined}
                anchorMessageId={null}
                onAnchorReady={() => {}}
                onAnchorSizeChanged={() => {}}
                contentInsetEndAdjustment={0}
                onIsAtEndChange={() => {}}
                liveFollowEnabled={true}
              />
            </div>
          </V1I18n>
        </HostProvider>
      );
    }

    root.render(<Harness />);
    cleanups.push(() => {
      root.unmount();
      client.close();
      host.remove();
    });
    await frames(10);

    // Switch to B while B streams a new chunk on every single frame (preventing runWhenReady's quiet-frame settle)
    let streamingText = "Streaming response line 1.\n";
    flushSync(() => {
      setHarness({
        key: "t-stream-b",
        working: true,
        entries: [
          ...baseB,
          {
            id: "stream-b-live",
            kind: "message",
            createdAt: at(999),
            message: {
              id: "stream-b-live" as never,
              role: "assistant",
              text: streamingText,
              runId: null,
              createdAt: at(999),
              updatedAt: at(999),
              streaming: true,
            },
          },
        ],
      });
    });

    const start = performance.now();
    let revealed = false;
    for (let f = 0; f < 120; f += 1) {
      streamingText += `Chunk ${f} more text.\n`;
      setHarness({
        key: "t-stream-b",
        working: true,
        entries: [
          ...baseB,
          {
            id: "stream-b-live",
            kind: "message",
            createdAt: at(999),
            message: {
              id: "stream-b-live" as never,
              role: "assistant",
              text: streamingText,
              runId: null,
              createdAt: at(999),
              updatedAt: at(999),
              streaming: true,
            },
          },
        ],
      });
      await frame();
      const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll");
      if (scroller && effectiveOpacity(scroller, host) === 1) {
        revealed = true;
        break;
      }
      if (performance.now() - start > 2000) break;
    }
    expect(revealed).toBe(true);
    const snap = measureTimelineGeometry(host);
    expect(snap.opacity).toBe(1);
    expect(snap.maxOverlap).toBeLessThanOrEqual(1);
  });
});
