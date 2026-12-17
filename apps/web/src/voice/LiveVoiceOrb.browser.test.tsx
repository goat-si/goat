// The Live presence orb and the person's lines in real Chromium with GOAT 2 tokens (Light & Dark): every visual state
// side by side, the halo that only the person's voice opens, motion that eases instead of jumping, the still ring under
// reduced motion, and a line that grows with a muted tentative tail and can be fixed in place.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "./liveVoicePanel.css";
import "../i18n/groups/liveVoiceOrb.ts";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { LiveUtterance } from "@goat2/client/live-transcript";
import { setWebLocaleForTest } from "../i18n/index";
import { escapeOwnedAbove } from "../ui-state/escapeStack";
import { LiveVoiceOrbCanvas } from "./LiveVoiceOrbCanvas";
import { LiveUtteranceBlock } from "./LiveUtteranceBlock";
import { LiveTranscript } from "./LiveTranscript";
import { addLiveMarker, dispatchLiveTimeline, liveTimelineNow, resetLiveTimeline } from "./liveVoiceTimeline";
import { resetAllLiveVoiceMeters, updateLiveVoiceAudioLevels } from "./liveVoiceAudioMeter";
import type { LiveVoiceOrbVisualState } from "./liveVoiceStateMachine";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SHOT_DIR = "../../../../.vitest/live-voice-shots";
const STATES: readonly LiveVoiceOrbVisualState[] = ["listening", "user_speaking", "assistant_speaking", "interrupted", "thinking", "working", "connecting", "reconnecting", "muted", "ended"];

let root: Root | null = null;
let host: HTMLElement | null = null;

afterEach(() => {
  if (root) act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
  resetAllLiveVoiceMeters();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-reduced-motion");
  setWebLocaleForTest("en");
});

function mount(node: ReturnType<typeof createElement>): HTMLElement {
  host = document.createElement("div");
  host.style.cssText = "padding:24px;background:var(--surface-well);color:var(--fg-primary);font:14px system-ui";
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root?.render(node));
  return host;
}

const frames = (n: number) => new Promise<void>((resolve) => {
  let left = n;
  const step = () => (--left <= 0 ? resolve() : requestAnimationFrame(step));
  requestAnimationFrame(step);
});

/** Alpha of the canvas pixel at distance r (CSS px) right of the orb's center. */
function alphaAt(canvas: HTMLCanvasElement, r: number): number {
  const ctx = canvas.getContext("2d")!;
  const scale = canvas.width / canvas.clientWidth;
  const c = canvas.width / 2;
  return ctx.getImageData(Math.round(c + r * scale), Math.round(c), 1, 1).data[3] ?? 0;
}

/** The disc's edge along the center row, in CSS px from the center. */
function discEdge(canvas: HTMLCanvasElement): number {
  const ctx = canvas.getContext("2d")!;
  const scale = canvas.width / canvas.clientWidth;
  const c = Math.round(canvas.width / 2);
  const row = ctx.getImageData(c, c, canvas.width - c, 1).data;
  for (let x = 0; x < canvas.width - c; x += 1) if ((row[x * 4 + 3] ?? 0) < 128) return x / scale;
  return (canvas.width - c) / scale;
}

const orb = (state: LiveVoiceOrbVisualState) => document.querySelector<HTMLCanvasElement>('[data-orb-state="' + state + '"] canvas')!;

for (const theme of ["light", "dark"] as const) {
  it(theme + ": every orb state reads apart, by shape and motion only", async () => {
    await page.viewport(900, 420);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    updateLiveVoiceAudioLevels(1, 0.3);
    mount(
      createElement(
        "div",
        { style: { display: "grid", gridTemplateColumns: "repeat(5, 140px)", gap: "28px 12px" } },
        ...STATES.map((state) =>
          createElement(
            "div",
            { key: state, style: { display: "flex", flexDirection: "column", alignItems: "center", gap: "10px" } },
            createElement(LiveVoiceOrbCanvas, { visualState: state, muted: state === "muted", size: 72 }),
            createElement("span", { style: { color: "var(--fg-muted)", fontSize: "12px" } }, state),
          ),
        ),
      ),
    );
    await frames(45);
    // The person speaking opens a halo outside the disc; GOAT speaking moves the disc and draws no halo.
    expect(alphaAt(orb("user_speaking"), 35)).toBeGreaterThan(0);
    expect(alphaAt(orb("assistant_speaking"), 35)).toBe(0);
    // A barge-in contracts the disc below the resting orb.
    expect(discEdge(orb("interrupted"))).toBeLessThan(discEdge(orb("listening")) - 1);
    // Each waiting state has its own ring; listening and speaking have none.
    for (const state of ["thinking", "working", "connecting", "reconnecting"] as const) {
      expect(document.querySelector('[data-orb-state="' + state + '"]')?.getAttribute("data-orb-ring")).toBe(state);
    }
    expect(document.querySelector('[data-orb-state="listening"] .goat2-live-orb-ring')).toBeNull();
    await page.screenshot({ path: SHOT_DIR + "/orb-states-" + theme + ".png" });
  });
}

it("eases into a louder reply over several frames instead of jumping in one", async () => {
  await page.viewport(400, 300);
  updateLiveVoiceAudioLevels(0, 0);
  mount(createElement(LiveVoiceOrbCanvas, { visualState: "assistant_speaking", muted: false, size: 120 }));
  await frames(20);
  const canvas = orb("assistant_speaking");
  const start = discEdge(canvas);
  updateLiveVoiceAudioLevels(0, 0.9);
  const edges: number[] = [];
  for (let i = 0; i < 40; i += 1) {
    await frames(1);
    edges.push(discEdge(canvas));
  }
  const end = edges.at(-1)!;
  expect(end - start).toBeGreaterThan(4);
  // No single frame carries more than a third of the move, and it gets there within 40 frames.
  const steps = edges.map((edge, i) => Math.abs(edge - (i === 0 ? start : edges[i - 1]!)));
  expect(Math.max(...steps)).toBeLessThan((end - start) / 3);
});

it("under GOAT's reduced motion setting the waiting ring is a still dotted circle", async () => {
  document.documentElement.setAttribute("data-reduced-motion", "true");
  mount(createElement(LiveVoiceOrbCanvas, { visualState: "working", muted: false, size: 72 }));
  await frames(2);
  const ring = document.querySelector<SVGElement>(".goat2-live-orb-ring")!;
  expect(getComputedStyle(ring).animationName).toBe("none");
  expect(getComputedStyle(ring.querySelector(".goat2-live-orb-ring-still")!).display).not.toBe("none");
  expect(getComputedStyle(ring.querySelector("path")!).display).toBe("none");
});

it("follows a state change after mount: a reply that starts moves the disc", async () => {
  await page.viewport(400, 300);
  updateLiveVoiceAudioLevels(0, 0.9);
  mount(createElement(LiveVoiceOrbCanvas, { visualState: "listening", muted: false, size: 120 }));
  await frames(30);
  const resting = discEdge(orb("listening"));
  act(() => root?.render(createElement(LiveVoiceOrbCanvas, { visualState: "assistant_speaking", muted: false, size: 120 })));
  await frames(40);
  // Before: the orb kept its listening pose, because the post-commit sync never ran again after mount.
  expect(discEdge(orb("assistant_speaking"))).toBeGreaterThan(resting + 4);
});


it("a re-render that changes nothing for a resting orb draws no frames", async () => {
  updateLiveVoiceAudioLevels(0, 0);
  const view = mount(createElement(LiveVoiceOrbCanvas, { visualState: "listening", muted: false, size: 72 }));
  await frames(30);
  let requested = 0;
  const original = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = (callback) => {
    requested += 1;
    return original(callback);
  };
  try {
    for (let i = 0; i < 5; i += 1) act(() => root?.render(createElement(LiveVoiceOrbCanvas, { visualState: "listening", muted: false, size: 72 })));
    // Six real frames, counted through the unspied scheduler.
    await new Promise<void>((resolve) => {
      let left = 6;
      const step = () => (--left <= 0 ? resolve() : original(step));
      original(step);
    });
    // Before: every parent render restarted the frame loop.
    expect(requested).toBe(0);
    expect(view.querySelector("canvas")).not.toBeNull();
  } finally {
    window.requestAnimationFrame = original;
  }
});

for (const theme of ["light", "dark"] as const) {
  it(theme + ": a line grows with a muted tentative tail, and a settled line is fixed in place", async () => {
    await page.viewport(520, 360);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const base = { kind: "utterance", role: "user", source: "", folded: false, providerFinal: false, lang: "ko", startedAtMs: 0, paragraphBreaks: [] } as const;
    const interim: LiveUtterance = { ...base, id: "u1", source: "오늘 배포 전에 PR 리뷰 먼저", text: "오늘 배포 전에", held: "PR 리뷰 먼저", state: "interim" };
    const settled: LiveUtterance = { ...base, id: "u2", text: "PR 4523 머지해줘", held: "", state: "final", providerFinal: true };
    const phantom: LiveUtterance = { ...base, id: "u3", text: "시청해 주셔서 감사합니다.", held: "", state: "final", providerFinal: true, heard: true };
    const looped: LiveUtterance = { ...base, id: "u4", text: "다음 단계로 가자 다음 단계로 가자 다음 단계로 가자", held: "", state: "final", providerFinal: true, heard: true };
    const typed: LiveUtterance = { ...base, id: "u5", text: "Thanks for watching", held: "", state: "final", providerFinal: true, lang: "en" };
    const view = mount(
      createElement(
        "div",
        { className: "goat2-live-timeline", style: { width: "420px", containerType: "inline-size" } },
        createElement(LiveUtteranceBlock, { item: interim, assistantName: "GOAT" }),
        createElement(LiveUtteranceBlock, { item: settled, assistantName: "GOAT", canCorrect: true }),
        createElement(LiveUtteranceBlock, { item: phantom, assistantName: "GOAT" }),
        createElement(LiveUtteranceBlock, { item: looped, assistantName: "GOAT" }),
        createElement(LiveUtteranceBlock, { item: typed, assistantName: "GOAT" }),
        createElement("div", { "data-echo": "" }, createElement(LiveUtteranceBlock, { item: { ...phantom, id: "u6", heard: false }, assistantName: "GOAT" })),
      ),
    );
    // A settled heard line that is only a silence phantom is not shown; a speech model's loop is shown once; a line the
    // person typed is never filtered.
    expect(view.textContent?.match(/시청해/gu)).toHaveLength(1);
    expect(view.textContent?.match(/다음 단계로 가자/gu)).toHaveLength(1);
    expect(view.textContent).toContain("Thanks for watching");
    // A line of unknown provenance (a v2 host caption may echo typed text) is never cleaned up, during or after the call.
    expect(view.querySelector("[data-echo]")?.textContent).toContain("시청해 주셔서 감사합니다.");
    const tail = view.querySelector<HTMLElement>("[data-live-tentative]")!;
    expect(tail.textContent).toBe(" PR 리뷰 먼저");
    const row = tail.closest<HTMLElement>("[data-live-utterance]")!;
    expect(getComputedStyle(tail).color).not.toBe(getComputedStyle(row).color);
    // Only a settled line of the person's offers the fix.
    expect(view.querySelectorAll("[data-live-correct]")).toHaveLength(1);
    const settledRow = view.querySelector<HTMLElement>("[data-live-correct]")!.closest<HTMLElement>("[data-live-utterance]")!;
    // The offer sits outside the bubble: the settled bubble is as tall as the one-line interim bubble.
    expect(Math.abs(settledRow.getBoundingClientRect().height - row.getBoundingClientRect().height)).toBeLessThan(2);
    await userEvent.hover(settledRow);
    await frames(2);
    await page.screenshot({ path: SHOT_DIR + "/utterance-tentative-" + theme + ".png" });
    act(() => view.querySelector<HTMLElement>("[data-live-correct]")!.click());
    const input = view.querySelector<HTMLInputElement>("[data-live-correct-input]")!;
    expect(input.value).toBe("PR 4523 머지해줘");
    expect(document.activeElement).toBe(input);
    // The open editor owns Escape, so the call's own Escape (collapse the panel) stands aside.
    expect(escapeOwnedAbove(input)).toBe(true);
    expect(view.querySelector<HTMLButtonElement>("[data-live-correct-send]")!.disabled).toBe(true);
    await page.screenshot({ path: SHOT_DIR + "/utterance-correct-" + theme + ".png" });
    act(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(view.querySelector("[data-live-correct-form]")).toBeNull();
  });
}

it("a line that started before the call moved, but settled after it, offers no fix; a line said after does", async () => {
  await page.viewport(520, 420);
  resetLiveTimeline();
  const start = liveTimelineNow();
  // The early line's reservation and the target change land on the same instant.
  const clock = performance.now;
  performance.now = () => start;
  act(() => {
    dispatchLiveTimeline({ kind: "speech_start", role: "user", itemId: "early", atMs: start });
    addLiveMarker("target_changed", "B");
    performance.now = clock;
    // The empty reservation expires on screen, then its final arrives late and lands after the marker.
    dispatchLiveTimeline({ kind: "tick", nowMs: start + 9_000 });
    dispatchLiveTimeline({ kind: "transcript", role: "user", itemId: "early", mode: "final", text: "A에서 한 말", sourceKind: "audio", atMs: start + 9_100 });
    dispatchLiveTimeline({ kind: "transcript", role: "user", itemId: "late", mode: "final", text: "B에서 한 말", sourceKind: "audio", atMs: start + 9_200 });
  });
  const summary = { hasItems: true, approvalCount: 0, runningCount: 0, running: null, tail: "", userSpeechStartedAtMs: null };
  const view = mount(createElement(LiveTranscript, { visualState: "listening", muted: false, assistantName: "GOAT", canType: true, protocol: 1, active: true, summary, onPreviewThread: () => {} }));
  try {
    await expect.poll(() => view.querySelectorAll('[data-live-utterance][data-role="user"]').length).toBe(2);
    const lines = [...view.querySelectorAll<HTMLElement>('[data-live-utterance][data-role="user"]')];
    const early = lines.find((line) => line.textContent?.includes("A에서 한 말"));
    const late = lines.find((line) => line.textContent?.includes("B에서 한 말"));
    expect(early).toBeDefined();
    // Before: the late-filled line sat after the marker and offered a fix that would have gone to B.
    expect(early?.querySelector("[data-live-correct]")).toBeNull();
    expect(late?.querySelector("[data-live-correct]")).not.toBeNull();
  } finally {
    act(() => resetLiveTimeline());
  }
});

it("an ordinary follow to another thread takes the fix away from the lines said before it", async () => {
  await page.viewport(520, 420);
  resetLiveTimeline();
  act(() => {
    dispatchLiveTimeline({ kind: "transcript", role: "user", itemId: "said-on-a", mode: "final", text: "A에서 한 말", sourceKind: "audio", atMs: liveTimelineNow() });
  });
  const summary = { hasItems: true, approvalCount: 0, runningCount: 0, running: null, tail: "", userSpeechStartedAtMs: null };
  const view = mount(createElement(LiveTranscript, { visualState: "listening", muted: false, assistantName: "GOAT", canType: true, protocol: 1, active: true, summary, onPreviewThread: () => {} }));
  try {
    await expect.poll(() => view.querySelector("[data-live-correct]") !== null).toBe(true);
    // The call follows B; no other row arrives.
    act(() => addLiveMarker("target_changed", "B"));
    // Before: the compiled row kept its cached answer and the pencil stayed on A's line.
    await expect.poll(() => view.querySelector("[data-live-correct]")).toBeNull();
  } finally {
    act(() => resetLiveTimeline());
  }
});
