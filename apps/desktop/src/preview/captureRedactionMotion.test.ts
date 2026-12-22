// The page's half of a screenshot that tolerates motion (captureRedactionPage.ts): every frame is sampled, small motion is
// reported as the box swept, and motion nobody could have watched still fails the check.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import NodeVm from "node:vm";
import { captureRedactionPage, type FrameVerification } from "./captureRedactionPage.ts";

type FakeAnimation = { playState: string; currentTime: number; pause(): void; play(): void };
type MutationRecordLike = { type: string; attributeName?: string; target: unknown; addedNodes: unknown[] };

const animation = (playState = "running"): FakeAnimation => ({
  playState,
  currentTime: 0,
  pause() { this.playState = "paused"; },
  play() { this.playState = "running"; },
});

/** A page with one password field, a manual clock and manual frames. */
const makePage = () => {
  const at = { left: 100, top: 40, now: 1_000 };
  const frames: Array<() => void> = [];
  const windowListeners = new Map<string, () => void>();
  const animations: FakeAnimation[] = [];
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
  class MockDocument {
    documentElement = { tagName: "HTML", isConnected: true, parentNode: null };
    querySelectorAll(selector: string) { return selector.includes("input") ? [field] : []; }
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
    performance: { now: () => at.now },
    Document: MockDocument, ShadowRoot: class {}, DocumentFragment: class {}, Element: MockElement,
    HTMLInputElement: MockElement, HTMLTextAreaElement: class {}, HTMLSelectElement: class {},
    Node: { TEXT_NODE: 3 }, NodeFilter: { SHOW_TEXT: 4 }, TextEncoder,
    MutationObserver: class {
      constructor(callback: (records: MutationRecordLike[]) => void) { onMutations = callback; }
      observe() {}
      disconnect() {}
      takeRecords() { return []; }
    },
    getComputedStyle: () => ({ overflow: "visible", overflowX: "visible", overflowY: "visible", display: "block", visibility: "visible", opacity: "1" }),
    requestAnimationFrame: (callback: () => void) => frames.push(callback),
    cancelAnimationFrame: () => {},
  };
  sandbox["globalThis"] = sandbox;
  NodeVm.runInNewContext(`(${captureRedactionPage.toString()})("s", "m", "helper", false)`, sandbox);
  const helper = sandbox["helper"] as {
    collect: (budget: number) => unknown;
    apply: (decision: { show: number[]; mask: number[]; maskAllText: boolean }) => boolean;
    verify: () => FrameVerification;
    cleanup: () => boolean;
  };
  helper.collect(64_000);
  helper.apply({ show: [], mask: [], maskAllText: false });
  assert.equal(helper.verify().ok, true);
  return {
    at, helper, animations, field,
    /** The next painted frame, ms after the last look. */
    frame: (ms = 16) => {
      at.now += ms;
      frames.splice(0).forEach((callback) => callback());
    },
    mutate: (record: Partial<MutationRecordLike>) => onMutations?.([{ type: "attributes", target: field, addedNodes: [], ...record }]),
    scroll: () => windowListeners.get("scroll")?.(),
  };
};

describe("motion while a screenshot is taken", () => {
  it("reports the box around every position a small motion went through", () => {
    const page = makePage();
    for (const left of [110, 130, 120, 100]) {
      page.at.left = left;
      // A script that animates by writing styles, and one that scrolls a little.
      page.mutate({ attributeName: "style" });
      page.scroll();
      page.frame();
    }
    const after = page.helper.verify();
    assert.equal(after.ok, true);
    assert.equal(after.rects?.[0]?.x, 100);
    const swept = after.sweptRects?.[0];
    assert.ok(swept && swept.x <= 100 && swept.x + swept.width >= 330, JSON.stringify(swept));
    page.helper.cleanup();
  });

  it("pauses an animation that starts during the capture and lets it go on afterwards", () => {
    const page = makePage();
    const started = animation();
    page.animations.push(started);
    page.at.top = 50;
    page.frame();
    assert.equal(started.playState, "paused");
    assert.equal(page.helper.verify().ok, true);
    page.helper.cleanup();
    assert.equal(started.playState, "running");
  });

  it("fails when a box moved past the cap, even if it came back", () => {
    const page = makePage();
    page.at.left = 100 + 65;
    page.frame();
    page.at.left = 100;
    page.frame();
    assert.equal(page.helper.verify().ok, false);
  });

  it("fails when something moved while no frame was looked at", () => {
    const unwatched = makePage();
    unwatched.at.left = 110;
    assert.equal(unwatched.helper.verify().ok, false, "no frame since the freeze");
    const stalled = makePage();
    stalled.frame();
    stalled.scroll();
    stalled.frame(500);
    assert.equal(stalled.helper.verify().ok, false, "half a second without a look");
    const quiet = makePage();
    quiet.frame(500);
    assert.equal(quiet.helper.verify().ok, true, "a slow page where nothing moved");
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
