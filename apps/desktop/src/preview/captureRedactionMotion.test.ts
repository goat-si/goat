// The page's half of a screenshot that tolerates motion (captureRedactionPage.ts): every style write is measured before it
// can be painted, small motion is reported as the box swept, and motion that may have been painted unseen fails the check.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import NodeVm from "node:vm";
import { captureRedactionPage, type FrameVerification } from "./captureRedactionPage.ts";

type FakeAnimation = { playState: string; currentTime: number; pause(): void; play(): void; effect?: { getComputedTiming(): object } };
type MutationRecordLike = { type: string; attributeName?: string; target: unknown; addedNodes: unknown[] };

const animation = (playState = "running"): FakeAnimation => ({
  playState,
  currentTime: 0,
  pause() { this.playState = "paused"; },
  play() { this.playState = "running"; },
});

/** A page with one password field, manual frames and, when asked for, an iframe the capture shows. */
const makePage = (options: { iframe?: "shown" | "hidden"; running?: FakeAnimation } = {}) => {
  const at = { left: 100, top: 40, frameLeft: 300 };
  const frames: Array<() => void> = [];
  const windowListeners = new Map<string, () => void>();
  const animations: FakeAnimation[] = options.running ? [options.running] : [];
  let onPaint: (() => void) | undefined;
  let onMutations: ((records: MutationRecordLike[]) => void) | undefined;
  class MockElement {
    tagName = "INPUT";
    type = "password";
    id = "pw";
    value = "super-secret";
    isConnected = true;
    parentNode: unknown = null;
    parentElement: unknown = null;
    getAttribute(name: string) { return name === "type" ? "password" : null; }
    hasAttribute() { return false; }
    matches(selector: string) { return selector.includes("input"); }
    getBoundingClientRect() { return { left: at.left, top: at.top, right: at.left + 200, bottom: at.top + 30 }; }
  }
  const field = new MockElement();
  class MockFrame extends MockElement {
    override tagName = "IFRAME";
    override matches(selector: string) { return selector.includes("iframe"); }
    override getBoundingClientRect() { return { left: at.frameLeft, top: 200, right: at.frameLeft + 200, bottom: 300 }; }
  }
  const owner = new MockFrame();
  class MockDocument {
    documentElement = { tagName: "HTML", isConnected: true, parentNode: null };
    querySelectorAll(selector: string) {
      return [...(selector.includes("input") ? [field] : []), ...(options.iframe && selector.includes("iframe") ? [owner] : [])];
    }
    createTreeWalker() { return { nextNode: () => null }; }
    getAnimations() { return animations; }
    addEventListener() {}
    removeEventListener() {}
  }
  const sandbox: Record<string, unknown> = {
    document: new MockDocument(),
    window: {
      innerWidth: 800, innerHeight: 600, devicePixelRatio: 2,
      addEventListener: (event: string, listener: () => void) => windowListeners.set(event, listener),
      removeEventListener() {},
    },
    Document: MockDocument, ShadowRoot: class {}, DocumentFragment: class {}, Element: MockElement,
    HTMLInputElement: MockElement, HTMLTextAreaElement: class {}, HTMLSelectElement: class {},
    Node: { TEXT_NODE: 3 }, NodeFilter: { SHOW_TEXT: 4 }, TextEncoder,
    MutationObserver: class {
      constructor(callback: (records: MutationRecordLike[]) => void) { onMutations = callback; }
      observe() {}
      disconnect() {}
      takeRecords() { return []; }
    },
    // Reports a newly observed element once, after the frame's scripts and before its paint.
    ResizeObserver: class {
      callback: () => void;
      constructor(callback: () => void) { this.callback = callback; }
      observe() { onPaint = this.callback; }
      disconnect() { onPaint = undefined; }
    },
    getComputedStyle: () => ({ overflow: "visible", overflowX: "visible", overflowY: "visible", display: "block", visibility: "visible", opacity: "1" }),
    requestAnimationFrame: (callback: () => void) => frames.push(callback),
    cancelAnimationFrame: () => {},
    setTimeout: () => 0,
  };
  sandbox["globalThis"] = sandbox;
  NodeVm.runInNewContext(`(${captureRedactionPage.toString()})("s", "m", "helper", false)`, sandbox);
  const helper = sandbox["helper"] as {
    collect: (budget: number) => unknown;
    apply: (decision: { show: number[]; mask: number[]; maskAllText: boolean }) => boolean;
    showOwner: (element: unknown, frameId: string) => boolean;
    verify: () => FrameVerification;
    painted: (waitMs: number) => Promise<boolean>;
    cleanup: () => boolean;
  };
  helper.collect(64_000);
  helper.apply({ show: [], mask: [], maskAllText: false });
  if (options.iframe === "shown") assert.equal(helper.showOwner(owner, "child"), true);
  assert.equal(helper.verify().ok, true);
  return {
    at, helper, animations, field,
    /** The next painted frame. scripts: what the page does in it after the helper looked. */
    frame: (scripts?: () => void) => {
      frames.splice(0).forEach((callback) => callback());
      scripts?.();
      const paint = onPaint;
      onPaint = undefined;
      paint?.();
    },
    mutate: (record: Partial<MutationRecordLike>) => onMutations?.([{ type: "attributes", target: field, addedNodes: [], ...record }]),
    skipPaint: () => frames.splice(0).forEach((callback) => callback()),
    /** A script moves something by writing a style; the observer hears of it before the next paint. */
    move: (to: Partial<typeof at>) => {
      Object.assign(at, to);
      onMutations?.([{ type: "attributes", attributeName: "style", target: field, addedNodes: [] }]);
    },
    scroll: () => windowListeners.get("scroll")?.(),
  };
};

describe("motion while a screenshot is taken", () => {
  it("reports the box around every position a small motion went through", () => {
    const page = makePage();
    for (const left of [110, 130, 120, 100]) {
      page.move({ left });
      page.frame();
    }
    const after = page.helper.verify();
    assert.equal(after.ok, true);
    assert.equal(after.rects?.[0]?.x, 100);
    const swept = after.sweptRects?.[0];
    assert.ok(swept && swept.x <= 100 && swept.x + swept.width >= 330, JSON.stringify(swept));
    page.helper.cleanup();
  });

  it("covers, or refuses past the cap, a move that was taken back before the next frame was looked at", () => {
    const small = makePage();
    small.frame();
    small.move({ left: 140 });
    small.move({ left: 100 });
    small.frame();
    const after = small.helper.verify();
    assert.equal(after.ok, true);
    const swept = after.sweptRects?.[0];
    assert.ok(swept && swept.x <= 100 && swept.x + swept.width >= 340, JSON.stringify(swept));
    const large = makePage();
    large.frame();
    large.move({ left: 400 });
    large.move({ left: 100 });
    large.frame();
    assert.equal(large.helper.verify().ok, false);
  });

  it("fails when a stylesheet moved the field for one frame, whatever style write follows", () => {
    const page = makePage();
    page.frame();
    page.frame(() => { page.at.left = 140; });
    // Taken back between two frames, together with a write to something else.
    page.move({ left: 100 });
    page.frame();
    assert.equal(page.helper.verify().ok, false);
  });

  it("keeps a stylesheet move that a style write followed before the paint", () => {
    const page = makePage();
    page.frame(() => { page.at.left = 140; page.move({}); });
    page.move({ left: 100 });
    page.frame();
    const after = page.helper.verify();
    assert.equal(after.ok, true);
    assert.ok((after.sweptRects?.[0]?.width ?? 0) >= 240, JSON.stringify(after.sweptRects));
  });

  it("fails when a frame could not be looked at before its paint", () => {
    const page = makePage();
    page.frame();
    page.skipPaint();
    page.frame();
    assert.equal(page.helper.verify().ok, false);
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
    const running = Object.assign(animation(), { currentTime: 40 });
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
    const nudge = (currentTime: number, timing: object) => {
      const running = Object.assign(animation(), { currentTime, effect: { getComputedTiming: () => timing } });
      const page = makePage({ running });
      void page.helper.painted(500);
      return running.currentTime - currentTime;
    };
    const loop = { delay: 0, duration: 200, endTime: Infinity, iterationStart: 0 };
    assert.equal(nudge(250, loop), 17);
    assert.equal(nudge(395, loop), -17, "the cycle ends in 5 ms");
    assert.equal(nudge(0, loop), 17);
    assert.equal(nudge(190, { ...loop, endTime: 200 }), -17, "the animation ends in 10 ms");
    assert.equal(nudge(40, { ...loop, delay: 50 }), -17, "it starts in 10 ms");
    assert.equal(nudge(12, { ...loop, duration: 20 }), -6);
    assert.equal(nudge(95, { ...loop, iterationStart: 0.5 }), -17, "it began half a cycle in");
  });

  it("fails when an animation ran before anything looked", () => {
    const scripted = makePage();
    scripted.animations.push(animation());
    scripted.frame();
    assert.equal(scripted.helper.verify().ok, false, "started without a style write");
    const underWay = makePage();
    underWay.animations.push(Object.assign(animation(), { currentTime: 40 }));
    underWay.move({ top: 50 });
    assert.equal(underWay.helper.verify().ok, false, "already painted when a style write was heard");
  });

  it("fails when a box moved past the cap, even if it came back", () => {
    const page = makePage();
    page.move({ left: 100 + 65 });
    page.move({ left: 100 });
    assert.equal(page.helper.verify().ok, false);
  });

  it("fails when something moved without a style write: it may have been painted anywhere", () => {
    const unseen = makePage();
    unseen.at.left = 110;
    assert.equal(unseen.helper.verify().ok, false, "no frame since the freeze");
    const sampled = makePage();
    sampled.at.left = 110;
    sampled.frame();
    assert.equal(sampled.helper.verify().ok, false, "a stylesheet or layout change seen a frame later");
    const scrolled = makePage();
    scrolled.scroll();
    assert.equal(scrolled.helper.verify().ok, false);
    const quiet = makePage();
    quiet.frame();
    assert.equal(quiet.helper.verify().ok, true, "a page where nothing moved");
  });

  it("fails when content changed, not only its place", () => {
    for (const record of [{ type: "characterData" }, { attributeName: "hidden" }, { attributeName: "open" }]) {
      const page = makePage();
      page.mutate({ target: { nodeType: 1, parentNode: null }, ...record });
      page.frame();
      assert.equal(page.helper.verify().ok, false, JSON.stringify(record));
    }
  });
});
