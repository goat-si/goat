import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  DisclosureFold,
  MediaRevealFrame,
  StreamingWordReveal,
  WebWorkShimmerArbiterProvider,
  createMotionController,
  useWebWorkShimmerTurn,
} from "./index.ts";
import { MOTION_TOKENS, type MotionTimerScheduler } from "@goat2/motion";
import "../bot-home/botChatPolish.css";
import "../mux/mux.css";
import "../terminals/terminals.css";
import "../settings/memory/memoryStyles.css";
import "../settings/setup/setupChecklist.css";
import "../onboarding/welcomeProviders.css";
import "../speech/readAloud.css";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  document.documentElement.removeAttribute("data-motion-rest");
  document.documentElement.removeAttribute("data-reduced-motion");
  document.body.innerHTML = "";
});

function mount(node: React.ReactNode): { container: HTMLDivElement; root: Root } {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(node));
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

function createFakeScheduler() {
  let nowMs = 0;
  let nextId = 1;
  const timers = new Map<number, { readonly dueAt: number; readonly fn: () => void }>();

  const scheduler: MotionTimerScheduler = {
    now: () => nowMs,
    setTimeout: (fn, delayMs) => {
      const id = nextId++;
      timers.set(id, { dueAt: nowMs + Math.max(0, delayMs), fn });
      return id;
    },
    clearTimeout: (handle) => {
      if (typeof handle === "number") timers.delete(handle);
    },
  };

  function advanceBy(ms: number) {
    const target = nowMs + ms;
    while (true) {
      let earliestId: number | null = null;
      let earliestDue = Infinity;
      for (const [id, entry] of timers) {
        if (entry.dueAt <= target && entry.dueAt < earliestDue) {
          earliestDue = entry.dueAt;
          earliestId = id;
        }
      }
      if (earliestId === null) break;
      const entry = timers.get(earliestId);
      timers.delete(earliestId);
      nowMs = earliestDue;
      entry?.fn();
    }
    nowMs = target;
  }

  return { scheduler, advanceBy };
}

describe("Web motion renderer (Chromium)", () => {
  it("DisclosureFold uses grid-template-rows 0fr <-> 1fr, lazy mounts, and unmounts after close", () => {
    let toggleRef: ((next: boolean) => void) | null = null;
    function Harness() {
      const [open, setOpen] = useState(false);
      toggleRef = setOpen;
      return (
        <DisclosureFold open={open}>
          {() => <div data-testid="fold-inner">Tool call details</div>}
        </DisclosureFold>
      );
    }

    const { container } = mount(<Harness />);
    const fold = container.querySelector<HTMLElement>("[data-goat-disclosure]");
    expect(fold).not.toBeNull();
    expect(fold?.getAttribute("data-goat-disclosure")).toBe("closed");
    expect(container.querySelector('[data-testid="fold-inner"]')).toBeNull();
    const closedStyle = getComputedStyle(fold as HTMLElement);
    expect(closedStyle.display).toBe("grid");
    expect(closedStyle.transitionProperty).toContain("grid-template-rows");
    expect(closedStyle.transitionProperty).not.toContain("height");

    act(() => toggleRef?.(true));
    expect(fold?.getAttribute("data-goat-disclosure")).toBe("open");
    expect(container.querySelector('[data-testid="fold-inner"]')?.textContent).toBe("Tool call details");
    expect(fold?.getAttribute("aria-hidden")).toBeNull();

    // Closing immediately marks inert & aria-hidden while keeping content during transition,
    // then unmounts on transitionend for grid-template-rows.
    act(() => toggleRef?.(false));
    expect(fold?.getAttribute("data-goat-disclosure")).toBe("closed");
    expect(fold?.getAttribute("aria-hidden")).toBe("true");
    expect(fold?.hasAttribute("inert")).toBe(true);
    expect(container.querySelector('[data-testid="fold-inner"]')).not.toBeNull();

    act(() => {
      const ev = new TransitionEvent("transitionend", {
        bubbles: true,
        propertyName: "grid-template-rows",
      });
      fold?.dispatchEvent(ev);
    });
    expect(container.querySelector('[data-testid="fold-inner"]')).toBeNull();
  });

  it("DisclosureFold disables transition and unmounts immediately under reduced motion", () => {
    document.documentElement.setAttribute("data-reduced-motion", "true");
    let toggleRef: ((next: boolean) => void) | null = null;
    function Harness() {
      const [open, setOpen] = useState(true);
      toggleRef = setOpen;
      return (
        <DisclosureFold open={open}>
          {() => <div data-testid="rm-inner">Instant close</div>}
        </DisclosureFold>
      );
    }

    const { container } = mount(<Harness />);
    const fold = container.querySelector<HTMLElement>("[data-goat-disclosure]");
    expect(container.querySelector('[data-testid="rm-inner"]')).not.toBeNull();
    expect(getComputedStyle(fold as HTMLElement).transitionProperty).toBe("none");

    act(() => toggleRef?.(false));
    expect(container.querySelector('[data-testid="rm-inner"]')).toBeNull();
  });

  it("MotionController freezes ambient animations at 20s idle and wakes on pointer activity", () => {
    const fake = createFakeScheduler();
    const controller = createMotionController({
      doc: document,
      win: window,
      scheduler: fake.scheduler,
      idleFreezeMs: MOTION_TOKENS.governance.idleFreezeMs,
    });
    cleanups.push(() => controller.dispose());

    const { container } = mount(
      <span
        data-testid="ambient-shimmer"
        data-goat-ambient-motion=""
        className="live-activity-focus"
        style={{ ["--visible-animation-state" as string]: "running" }}
      />,
    );
    const shimmer = container.querySelector<HTMLElement>('[data-testid="ambient-shimmer"]');
    expect(document.documentElement.getAttribute("data-motion-rest")).toBeNull();
    expect(getComputedStyle(shimmer as HTMLElement).animationPlayState).toBe("running");

    fake.advanceBy(MOTION_TOKENS.governance.idleFreezeMs);
    expect(document.documentElement.getAttribute("data-motion-rest")).toBe("true");
    expect(getComputedStyle(shimmer as HTMLElement).animationPlayState).toBe("paused");
    expect(getComputedStyle(shimmer as HTMLElement).willChange).toBe("auto");

    window.dispatchEvent(new Event("pointerdown"));
    expect(document.documentElement.getAttribute("data-motion-rest")).toBeNull();
    expect(getComputedStyle(shimmer as HTMLElement).animationPlayState).toBe("running");
  });

  it("runs each running indicator only while observed, rests it at 20s, and never lets its loop hold the rest off", () => {
    // The test page runs in an iframe that may not hold the focus; the app here is the window in use.
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
    cleanups.push(() => focus.mockRestore());
    const fake = createFakeScheduler();
    const controller = createMotionController({
      doc: document,
      win: window,
      // Phase alignment frames are not under test here: hand the clock a frame source that never fires.
      scheduler: { ...fake.scheduler, requestFrame: () => 0, cancelFrame: () => undefined },
      idleFreezeMs: MOTION_TOKENS.governance.idleFreezeMs,
    });
    cleanups.push(() => controller.dispose());

    const indicators = (
      [
        ["bot-active-work-dot", "bot-active-work-ring", null],
        ["goat-mux-spinner", "goat-mux-spin", null],
        ["goat-terminals-dot", "goat-terminals-pulse", "working"],
        ["memory-dream-spinner", "memory-dream-spin", null],
        ["goat2-setup-spinner", "goat2-setup-spin", null],
        ["welcome-provider-skeleton", "welcome-provider-pulse", null],
        ["welcome-provider-progress-indeterminate", "welcome-provider-indeterminate", null],
        ["read-aloud-wave-bar", "read-aloud-wave-pulse", null],
      ] as const
    ).map(([className, animationName, status]) => {
      const element = document.createElement("span");
      element.className = className;
      if (status) element.dataset.status = status;
      document.body.append(element);
      return { element, animationName };
    });
    const playStates = () => indicators.map(({ element }) => getComputedStyle(element).animationPlayState);

    for (const { element, animationName } of indicators) {
      const style = getComputedStyle(element);
      expect(style.animationName).toBe(animationName);
      expect(style.animationIterationCount).toBe("infinite");
    }
    // Not observed (off screen, or no observer yet): paused.
    expect(new Set(playStates())).toEqual(new Set(["paused"]));
    // observeVisibleAnimation marks an on-screen indicator running.
    for (const { element } of indicators) element.style.setProperty("--visible-animation-state", "running");
    expect(new Set(playStates())).toEqual(new Set(["running"]));

    // The indicators keep (re)starting every 2.5 s; the page still rests 20 s after the controller started.
    for (let elapsed = 2_500; elapsed <= 30_000; elapsed += 2_500) {
      fake.advanceBy(2_500);
      for (const { element, animationName } of indicators) {
        element.dispatchEvent(new AnimationEvent("animationstart", { animationName, bubbles: true }));
      }
      expect(document.documentElement.getAttribute("data-motion-rest")).toBe(elapsed >= 20_000 ? "true" : null);
    }
    expect(new Set(playStates())).toEqual(new Set(["paused"]));

    // A one-shot animation starting is still a delta: it wakes the page and the indicators run again.
    const oneShot = document.createElement("span");
    oneShot.className = "goat-mux-spinner";
    oneShot.style.setProperty("animation-iteration-count", "1");
    document.body.append(oneShot);
    oneShot.dispatchEvent(new AnimationEvent("animationstart", { animationName: "goat-mux-spin", bubbles: true }));
    expect(document.documentElement.getAttribute("data-motion-rest")).toBeNull();
    expect(new Set(playStates())).toEqual(new Set(["running"]));
  });

  it("MediaRevealFrame reserves aspect ratio with zero standing will-change and respects reduced motion", () => {
    const { container } = mount(
      <MediaRevealFrame
        phase="loading"
        aspectRatio="16:9"
        label="Loading image"
        data-markdown-media-state="loading"
      />,
    );
    const frame = container.querySelector<HTMLElement>("[data-goat-media-frame]");
    const shimmer = container.querySelector<HTMLElement>("[data-goat-media-shimmer]");
    expect(frame?.tagName).toBe("SPAN");
    expect(frame?.style.aspectRatio).toBe("16 / 9");
    expect(shimmer).not.toBeNull();
    expect(getComputedStyle(shimmer as HTMLElement).willChange).toBe("auto");

    document.documentElement.setAttribute("data-reduced-motion", "true");
    const reduced = mount(
      <MediaRevealFrame phase="loading" aspectRatio="1:1" label="Static loading" />,
    );
    expect(reduced.container.querySelector("[data-goat-media-shimmer]")).toBeNull();
  });

  it("StreamingWordReveal renders plain text when reduced motion is enabled and fades words when active", () => {
    let setTextRef: ((next: string) => void) | null = null;
    function Harness() {
      const [text, setText] = useState("Hello");
      setTextRef = setText;
      return <StreamingWordReveal text={text} active />;
    }

    const { container } = mount(<Harness />);
    act(() => setTextRef?.("Hello 안녕 world"));
    const wordSpans = container.querySelectorAll("[data-goat-reveal-word]");
    expect(wordSpans.length).toBeGreaterThan(0);
    expect(container.textContent).toBe("Hello 안녕 world");

    document.documentElement.setAttribute("data-reduced-motion", "true");
    const reduced = mount(<StreamingWordReveal text="No motion text" active />);
    expect(reduced.container.querySelectorAll("[data-goat-reveal-word]").length).toBe(0);
    expect(reduced.container.textContent).toBe("No motion text");
  });

  it("StreamingWordReveal starts no word fades while its text is off-screen and fades new words once it is in view", async () => {
    let setTextRef: ((next: string) => void) | null = null;
    function Harness() {
      const [text, setText] = useState("Hello");
      setTextRef = setText;
      return <StreamingWordReveal text={text} active />;
    }
    const { container } = mount(<Harness />);
    let text = "Hello";
    const append = (more: string) => {
      text += more;
      act(() => setTextRef?.(text));
    };
    const words = () => container.querySelectorAll("[data-goat-reveal-word]").length;
    const wordFades = () =>
      document.getAnimations().filter((a) => (a as CSSAnimation).animationName === "goat-word-reveal").length;

    container.style.cssText = "position: absolute; top: 5000px";
    await vi.waitFor(() => {
      append(" below");
      expect(words()).toBe(0);
    });
    for (let i = 0; i < 5; i += 1) append(` streamed ${i}`);
    expect(words()).toBe(0);
    expect(wordFades()).toBe(0);
    expect(container.textContent).toBe(text);

    container.style.cssText = "";
    await vi.waitFor(() => {
      append(" seen");
      expect(words()).toBeGreaterThan(0);
    });
    expect(container.textContent).toBe(text);
  });

  it("WebWorkShimmerArbiter grants at most one shimmer by rank", async () => {
    function Probe({ id, rank }: { readonly id: string; readonly rank: number }) {
      const active = useWebWorkShimmerTurn(true, rank);
      return <span data-testid={id} data-shimmer-owner={active ? "true" : "false"} />;
    }

    const { container } = mount(
      <WebWorkShimmerArbiterProvider>
        <Probe id="low" rank={1} />
        <Probe id="high" rank={3} />
      </WebWorkShimmerArbiterProvider>,
    );

    await vi.waitFor(() => {
      expect(container.querySelector('[data-testid="high"]')?.getAttribute("data-shimmer-owner")).toBe("true");
      expect(container.querySelector('[data-testid="low"]')?.getAttribute("data-shimmer-owner")).toBe("false");
    });
  });
});
