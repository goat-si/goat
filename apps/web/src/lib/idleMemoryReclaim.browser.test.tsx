// P14-6 pillar 3 in Chromium: an idle reclaim pass releases the shared syntax highlighter, an unused diff worker pool,
// the idle image worker and the font probe canvas, only when nothing uses them, and each comes back on its next use.
import { isHighlighterLoaded } from "@pierre/diffs";
import { createElement, Suspense, useEffect, useState } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { isFontFamilyAvailable } from "../appearanceFonts.ts";
import { HighlightedTokens } from "../components/chat/HighlightedTokens.tsx";
import { useDiffWorkerPool } from "../components/DiffWorkerPoolProvider.tsx";
import { createComposerImageThumbnail } from "./imageCompression.ts";
import { noteIdleReclaimCandidate, registerIdleReclaimer, setIdleReclaimBusy } from "./idleMemoryReclaim.ts";
import { getSyntaxHighlighterPromise } from "./syntaxHighlighting.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The pass waits for an idle period, which a loaded parallel run may not give for seconds: run it as a microtask.
function runIdleCallbacksAsMicrotasks(): void {
  vi.stubGlobal("requestIdleCallback", (run: IdleRequestCallback) => {
    queueMicrotask(() => run({ didTimeout: false, timeRemaining: () => 50 }));
    return 1;
  });
}

/** One reclaim pass, `elapsedMs` after now by the page's clock. */
async function reclaimPass(elapsedMs = 0): Promise<void> {
  runIdleCallbacksAsMicrotasks();
  const clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + elapsedMs);
  try {
    noteIdleReclaimCandidate("window-blur");
    await new Promise<void>((resolve) => queueMicrotask(resolve));
  } finally {
    clock.mockRestore();
  }
}

afterEach(() => {
  setIdleReclaimBusy(false);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("disposes the shared highlighter only when no view drew with it for a while, and creates it again on the next use", async () => {
  const first = await getSyntaxHighlighterPromise("typescript");
  expect(first.codeToTokens("const a = 1", { lang: "typescript", theme: "goat-light" }).tokens.length).toBe(1);

  // A streaming turn keeps it.
  setIdleReclaimBusy(true);
  await reclaimPass(60_000);
  expect(isHighlighterLoaded()).toBe(true);
  setIdleReclaimBusy(false);

  // A mounted highlighting component keeps it (its lease), and so does a @pierre/diffs view on the page.
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(createElement(Suspense, { fallback: null }, createElement(HighlightedTokens, { code: "let b = 2", language: "typescript", theme: "light" })));
  });
  await expect.poll(() => host.textContent).toContain("let b = 2");
  await reclaimPass(60_000);
  expect(isHighlighterLoaded()).toBe(true);
  await act(async () => root.unmount());
  const diffs = document.createElement("diffs-container");
  document.body.append(diffs);
  await reclaimPass(60_000);
  expect(isHighlighterLoaded()).toBe(true);
  diffs.remove();

  // Nothing left that draws: a pass right after the last view left (a thread switch, and maybe back) keeps it; one
  // after it sat unused releases it, and the next request builds a working one.
  await reclaimPass();
  expect(isHighlighterLoaded()).toBe(true);
  await reclaimPass(60_000);
  expect(isHighlighterLoaded()).toBe(false);
  const second = await getSyntaxHighlighterPromise("typescript");
  expect(second).not.toBe(first);
  expect(second.codeToTokens("const c = 3", { lang: "typescript", theme: "goat-light" }).tokens.length).toBe(1);
  // A load that just settled outlives a pass soon after (a render React retries may still read it), then goes.
  await reclaimPass();
  expect(isHighlighterLoaded()).toBe(true);
  await reclaimPass(60_000);
  expect(isHighlighterLoaded()).toBe(false);
  host.remove();
});

it("ends a diff worker pool no view used for a while at a pass instead of after its TTL", async () => {
  const pools: unknown[] = [];
  function PoolProbe() {
    pools.push(useDiffWorkerPool());
    return null;
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => root.render(createElement(PoolProbe)));
  const first = pools.at(-1);
  expect(first).toBeDefined();
  await act(async () => root.render(createElement("div")));
  // Within the TTL a remount gets the same pool back, even after a pass soon after the last view left.
  await reclaimPass();
  await act(async () => root.render(createElement(PoolProbe)));
  expect(pools.at(-1)).toBe(first);
  await act(async () => root.render(createElement("div")));
  await reclaimPass(15_000);
  await act(async () => root.render(createElement(PoolProbe)));
  expect(pools.at(-1)).toBeDefined();
  expect(pools.at(-1)).not.toBe(first);
  await act(async () => root.unmount());
});

it("ends the idle image worker and starts a new one for the next image", async () => {
  const created: Worker[] = [];
  const terminated: Worker[] = [];
  const RealWorker = Worker;
  vi.stubGlobal("Worker", class extends RealWorker {
    constructor(url: string | URL, options?: WorkerOptions) {
      super(url, options);
      created.push(this);
    }
    override terminate(): void {
      terminated.push(this);
      super.terminate();
    }
  });
  const canvas = new OffscreenCanvas(64, 48);
  const context = canvas.getContext("2d");
  if (!context) throw new Error("no 2d context");
  context.fillStyle = "#2a6";
  context.fillRect(0, 0, 64, 48);
  const png = async (name: string) => new File([await canvas.convertToBlob({ type: "image/png" })], name, { type: "image/png" });
  expect(await createComposerImageThumbnail(await png("a.png"))).toMatch(/^data:image\//);
  expect(created).toHaveLength(1);
  await reclaimPass();
  expect(terminated).toEqual([created[0]]);
  expect(await createComposerImageThumbnail(await png("b.png"))).toMatch(/^data:image\//);
  expect(created).toHaveLength(2);
});

it("frees the font probe canvas and creates a new one on the next probe", async () => {
  const createElementSpy = vi.spyOn(document, "createElement");
  const isCanvas = (tag: unknown) => String(tag) === "canvas";
  const canvasesMade = () => createElementSpy.mock.calls.filter(([tag]) => isCanvas(tag)).length;
  isFontFamilyAvailable("Menlo");
  const afterFirst = canvasesMade();
  isFontFamilyAvailable("Monaco");
  expect(canvasesMade()).toBe(afterFirst);
  const probe = createElementSpy.mock.results.filter((_, index) => isCanvas(createElementSpy.mock.calls[index]?.[0])).at(-1)?.value as HTMLCanvasElement | undefined;
  await reclaimPass();
  if (probe) expect(probe.width * probe.height).toBe(0);
  isFontFamilyAvailable("Courier New");
  expect(canvasesMade()).toBe(afterFirst + 1);
});

it("answers the desktop app's flush only after a view the pass changed ran its effect cleanup", async () => {
  // Outside act(): React's own scheduler decides when the render and the cleanup run, as in the app.
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = false;
  let flush: (() => void | Promise<void>) | undefined;
  window.goat2Desktop = {
    platform: "darwin",
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
    onMemoryFlushRequest: (listener) => {
      flush = listener;
      return () => undefined;
    },
  };
  let held = false;
  function Surface() {
    useEffect(() => {
      held = true;
      return () => {
        held = false;
      };
    }, []);
    return null;
  }
  function Terminal() {
    const [suspended, setSuspended] = useState(false);
    useEffect(() => registerIdleReclaimer(() => setSuspended(true)), []);
    return suspended ? null : createElement(Surface);
  }
  const root = createRoot(document.createElement("div"));
  try {
    root.render(createElement(Terminal));
    await expect.poll(() => held && flush !== undefined).toBe(true);
    await flush?.();
    expect(held).toBe(false);
  } finally {
    root.unmount();
    delete window.goat2Desktop;
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  }
});
