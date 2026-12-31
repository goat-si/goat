// The page's half of a screenshot that tolerates motion (captureRedactionPage.ts): every style write is measured before it
// can be painted, small motion is reported as the box swept, and motion that may have been painted unseen fails the check.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import NodeVm from "node:vm";
import { recordingOverlay } from "./recordingOverlay.ts";
import { captureRedactionPage, type FrameVerification, type FrameDecision } from "./captureRedactionPage.ts";

type FakeAnimation = { playState: string; currentTime: number; pause(): void; play(): void; effect?: { getComputedTiming(): object } };
type MutationRecordLike = { type: string; attributeName?: string; target: unknown; addedNodes: unknown[] };

const animation = (currentTime = 0): FakeAnimation => ({
  playState: "running", currentTime,
  pause() { this.playState = "paused"; },
  play() { this.playState = "running"; },
});

type PageHelper = {
  collect(budget: number): unknown;
  apply(decision: FrameDecision): boolean;
  showOwner(element: unknown, frameId: string): boolean;
  verify(): FrameVerification;
  painted(waitMs: number): Promise<boolean>;
  cleanup(): boolean;
};

function makePage(options: {
  mode?: "motion" | "static" | "raf" | "live";
  iframe?: "shown" | "hidden";
  running?: FakeAnimation;
} = {}) {
  const mode = options.mode ?? "motion";
  const at = { left: mode === "motion" ? 100 : 20, top: 40, frameLeft: 300 };
  const stack: MockElement[] = [];
  const frames: Array<() => void> = [];
  const animations = options.running ? [options.running] : [];
  let scroll: (() => void) | undefined;
  let onPaint: (() => void) | undefined;
  let onMutations: ((records: MutationRecordLike[]) => void) | undefined;

  class MockElement {
    tagName: string;
    isConnected = true;
    parentNode: MockElement | null = null;
    parentElement: MockElement | null = null;
    style = {};
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    getAttribute(name: string) { return name === "type" && this.tagName === "INPUT" ? "password" : null; }
    setAttribute() {}
    hasAttribute() { return false; }
    appendChild(child: MockElement) {
      return Object.assign(child, { parentNode: this, parentElement: this, isConnected: true });
    }
    removeChild(child: MockElement) { return Object.assign(child, { parentNode: null, isConnected: false }); }
    attachShadow() { return new MockElement("shadow"); }
    hidePopover() {
      const index = stack.indexOf(this);
      if (index >= 0) stack.splice(index, 1);
    }
    showPopover() {
      this.hidePopover();
      stack.push(this);
    }
    matches(selector: string) {
      return selector === ":popover-open" ? stack.includes(this) : selector.includes(this.tagName.toLowerCase());
    }
    getBoundingClientRect() {
      if (this === owner) return { left: at.frameLeft, top: 200, right: at.frameLeft + 200, bottom: 300 };
      if (mode === "live") return { left: 10, top: 20, right: 130, bottom: 48 };
      return { left: at.left, top: at.top, right: at.left + 200, bottom: at.top + (mode === "motion" ? 30 : 32) };
    }
  }
  class Input extends MockElement {
    type = "password";
    id = "pw";
    value = "super-secret";
  }
  const field = new Input("input");
  const owner = new MockElement("iframe");
  class MockDocument {
    documentElement = new MockElement("html");
    createElement(tag: string) { return new MockElement(tag); }
    querySelectorAll(selector: string) {
      if (selector === ":modal, :popover-open") return [...stack];
      const elements = options.iframe ? [field, owner] : [field];
      return elements.filter(el => el.isConnected && el.matches(selector));
    }
    createTreeWalker() { return { nextNode: () => null }; }
    addEventListener() {}
    removeEventListener() {}
  }
  const document = new MockDocument();
  if (mode === "motion" || mode === "raf") Object.assign(document, { getAnimations: () => animations });
  const sandbox: Record<string, unknown> = {
    document,
    window: {
      innerWidth: 800, innerHeight: 600, devicePixelRatio: 2,
      addEventListener(event: string, listener: () => void) { if (event === "scroll") scroll = listener; },
      removeEventListener() {},
    },
    Document: MockDocument, ShadowRoot: class {}, DocumentFragment: class {}, Element: MockElement,
    HTMLInputElement: Input, HTMLTextAreaElement: class {}, HTMLSelectElement: class {},
    Node: { TEXT_NODE: 3 }, NodeFilter: { SHOW_TEXT: 4 }, TextEncoder,
    MutationObserver: class {
      constructor(callback: (records: MutationRecordLike[]) => void) { onMutations = callback; }
      observe() {}
      disconnect() {}
      takeRecords() { return []; }
    },
    getComputedStyle: () => ({
      overflow: "visible", overflowX: "visible", overflowY: "visible", display: "block", visibility: "visible", opacity: "1",
    }),
  };
  if (mode !== "static") Object.assign(sandbox, {
    requestAnimationFrame: (callback: () => void) => frames.push(callback),
    cancelAnimationFrame: () => {},
  });
  if (mode === "motion") Object.assign(sandbox, {
    // Reports a newly observed element once, after the frame's scripts and before its paint.
    ResizeObserver: class {
      callback: () => void;
      constructor(callback: () => void) { this.callback = callback; }
      observe() { onPaint = this.callback; }
      disconnect() { onPaint = undefined; }
    },
    setTimeout: () => 0,
  });
  const decision = { show: [], mask: [], maskAllText: false };
  const install = (key: string) => {
    const installer: typeof captureRedactionPage = NodeVm.runInNewContext(`(${captureRedactionPage})`, sandbox);
    const live = mode === "live" && NodeVm.runInNewContext(`({overlay: ${recordingOverlay}, signalPrivate() {}})`, sandbox);
    assert.equal(installer("data-s", "data-m", key, live), true);
    const helper = sandbox[key] as PageHelper;
    if (mode !== "live") {
      helper.collect(mode === "raf" ? 100_000 : mode === "static" ? 65_536 : 64_000);
      helper.apply(decision);
      if (options.iframe === "shown") assert.equal(helper.showOwner(owner, "child"), true);
    }
    const initial = helper.verify();
    assert.equal(initial.ok, true);
    return { helper, initial };
  };
  const skipPaint = () => frames.splice(0).forEach(callback => callback());
  const mutate = (record: Partial<MutationRecordLike>) =>
    onMutations?.([{ type: "attributes", target: field, addedNodes: [], ...record }]);
  return {
    ...install("helper"), install, decision, stack, document, frames, field, at, animations, mutate, skipPaint,
    scroll: () => scroll?.(),
    move(to: Partial<typeof at>) {
      Object.assign(at, to);
      mutate({ attributeName: "style" });
    },
    frame(scripts?: () => void) {
      skipPaint();
      scripts?.();
      const paint = onPaint;
      onPaint = undefined;
      paint?.();
    },
  };
}

describe("P1-1: CaptureRedaction geometry freeze across delayed capture", () => {
  it("rejects fail-closed when a password field moves or disappears between pre-capture verify and post-capture verify", () => {
    const { at, field, helper, initial, decision, scroll } = makePage({ mode: "static" });
    assert.equal(initial.rects?.length, 1);
    at.left = 240;
    assert.equal(helper.verify().ok, false, "moved password field");
    at.left = 20;
    helper.apply(decision);
    assert.equal(helper.verify().ok, true);
    field.isConnected = false;
    assert.equal(helper.verify().ok, false, "disappeared password field");
    field.isConnected = true;
    helper.apply(decision);
    assert.equal(helper.verify().ok, true);
    scroll();
    assert.equal(helper.verify().ok, false, "scroll shift");
    helper.cleanup();
  });
  it("P1-1 R2: A->B->A CSS animation/transform drift mid-capture (zero DOM mutation) and running Web Animations fail closed", () => {
    const running = animation(42);
    const { helper, at, frames, animations, install } = makePage({ mode: "raf", running });
    assert.equal(running.playState, "paused");
    at.left = 260;
    const tick = frames.shift();
    assert.ok(tick, "capture watch rAF must be armed");
    tick();
    at.left = 20;
    const after = helper.verify();
    assert.equal(after.ok, false, "the field already returned to its starting position");
    assert.ok(after.failures > 0);
    helper.cleanup();
    assert.equal(running.playState, "running");

    const next = install("second").helper;
    animations.push({ playState: "running", currentTime: 5, pause() {}, play() {} });
    assert.equal(next.verify().ok, false, "new animation started during capture");
    next.cleanup();
  });
  it("P1-2 R2: mid-recording modal/popover forces hidePopover+showPopover re-promotion and fails closed if promotion throws", () => {
    const { helper, stack, document } = makePage({ mode: "live" });
    assert.equal(stack.length, 1);
    const overlay = stack[0];
    assert.ok(overlay);
    const dialog = document.createElement("dialog");
    stack.push(dialog);
    assert.equal(stack.at(-1), dialog);
    assert.equal(helper.verify().ok, true);
    assert.equal(stack.at(-1), overlay, "overlay must re-promote above the dialog");
    overlay.showPopover = () => { throw new Error("popover blocked"); };
    stack.push(document.createElement("div"));
    const failed = helper.verify();
    assert.equal(failed.ok, false);
    assert.ok(failed.failures > 0);
    helper.cleanup();
  });
});

describe("motion while a screenshot is taken", () => {
  type Page = ReturnType<typeof makePage>;
  type Step = (page: Page) => void;
  const frame: Step = page => page.frame();
  const move = (left: number): Step => page => page.move({ left });
  const shift: Step = page => { page.at.left = 110; };
  const check = (ok: boolean, ...steps: Step[]) => {
    const page = makePage();
    for (const step of steps) step(page);
    const result = page.helper.verify();
    assert.equal(result.ok, ok);
    page.helper.cleanup();
    return result;
  };
  const covers = (result: FrameVerification, right: number) => {
    const swept = result.sweptRects?.[0];
    assert.ok(swept && swept.x <= 100 && swept.x + swept.width >= right, JSON.stringify(swept));
  };
  it("reports the box around every position a small motion went through", () => {
    const after = check(true, ...[110, 130, 120, 100].flatMap(left => [move(left), frame]));
    assert.equal(after.rects?.[0]?.x, 100);
    covers(after, 330);
  });
  it("covers, or refuses past the cap, a move that was taken back before the next frame was looked at", () => {
    covers(check(true, frame, move(140), move(100), frame), 340);
    check(false, frame, move(400), move(100), frame);
  });

  // The stylesheet shifts the field after the capture helper's frame callback and before paint.
  const stylesheet = (write: boolean): Step => page => page.frame(() => {
    page.at.left = 140;
    if (write) page.move({});
  });
  it("fails when a stylesheet moved the field for one frame, whatever style write follows", () => {
    check(false, frame, stylesheet(false), move(100), frame);
  });
  it("keeps a stylesheet move that a style write followed before the paint", () => {
    const after = check(true, stylesheet(true), move(100), frame);
    assert.ok((after.sweptRects?.[0]?.width ?? 0) >= 240, JSON.stringify(after.sweptRects));
  });
  it("fails when a frame could not be looked at before its paint", () => {
    check(false, frame, page => page.skipPaint(), frame);
  });
  it("fails when a box moved past the cap, even if it came back", () => {
    check(false, move(165), move(100));
  });
  it("fails when something moved without a style write: it may have been painted anywhere", () => {
    check(false, shift);
    check(false, shift, frame);
    check(false, page => page.scroll());
    check(true, frame);
  });
  it("fails when content changed, not only its place", () => {
    for (const record of [{ type: "characterData" }, { attributeName: "hidden" }, { attributeName: "open" }]) {
      check(false, page => page.mutate({ target: { nodeType: 1, parentNode: null }, ...record }), frame);
    }
  });
  it("reports how far an iframe was from where it ended, across a change of direction", () => {
    const page = makePage({ iframe: "shown" });
    for (const frameLeft of [350, 250]) {
      page.move({ frameLeft });
      page.frame();
    }
    const after = page.helper.verify();
    assert.equal(after.ok, true);
    assert.equal(after.childFrameRects?.["child"]?.x, 250);
    assert.equal(after.childFrameDrift?.["child"], 100);
  });
  it("counts the iframes that stay masked", () => {
    assert.equal(makePage({ iframe: "hidden" }).helper.verify().hiddenOwners, 1);
    assert.equal(makePage({ iframe: "shown" }).helper.verify().hiddenOwners, 0);
  });
  it("pauses an animation a style write starts and lets it go on afterwards", () => {
    const page = makePage();
    const started = animation();
    page.animations.push(started);
    page.move({ top: 50 });
    assert.equal(started.playState, "paused");
    page.frame();
    assert.equal(page.helper.verify().ok, true);
    page.helper.cleanup();
    assert.equal(started.playState, "running");
  });
  it("paints a paused animation a frame away and back, so that the screen shows it where it was paused", async () => {
    const running = animation(40);
    const page = makePage({ running });
    assert.equal(running.playState, "paused");
    let done = false;
    const painted = page.helper.painted(500).then(() => { done = true; });
    assert.equal(running.currentTime, 57);
    page.frame();
    assert.equal(running.currentTime, 57, "one whole frame shows the other place");
    page.frame();
    assert.equal(running.currentTime, 40);
    page.frame();
    await Promise.resolve();
    assert.equal(done, false, "the frame that puts it back is still under way");
    page.frame();
    await painted;
    assert.equal(page.helper.verify().ok, true);
  });
  it("nudges an animation without crossing into another cycle", () => {
    const loop = { delay: 0, duration: 200, endTime: Infinity, iterationStart: 0 };
    for (const [time, override, delta] of [
      [250, {}, 17], [395, {}, -17], [0, {}, 17], [190, { endTime: 200 }, -17],
      [40, { delay: 50 }, -17], [12, { duration: 20 }, -6], [95, { iterationStart: 0.5 }, -17],
    ] as const) {
      const running = animation(time);
      running.effect = { getComputedTiming: () => ({ ...loop, ...override }) };
      void makePage({ running }).helper.painted(500);
      assert.equal(running.currentTime - time, delta, JSON.stringify({ time, override }));
    }
  });
  it("fails when an animation ran before anything looked", () => {
    check(false, page => page.animations.push(animation()), frame);
    check(false, page => page.animations.push(animation(40)), page => page.move({ top: 50 }));
  });
});
