// Runs the scripts humanYield.ts puts into a page: what counts as the person taking over, and what is only the agent's
// own input arriving.
import * as vm from "node:vm";
import { describe, expect, it, vi } from "vitest";
import {
  AGENT_INPUT_ECHO_MS,
  AGENT_INPUT_GRACE_MS,
  FrameWatch,
  LISTEN_AGAIN_SCRIPT,
  buildAgentInputWindowScript,
  buildTrustedInputWatcherScript,
  expectedInputEchoes,
} from "../takeoverGuards.ts";
import { IDLE_DETACH_MS } from "../debuggerPolicy.ts";
import { FakeClock, makeDebuggerHarness, makeTab } from "./testHelpers.ts";

type Listener = (event: Record<string, unknown>) => void;

/** A page with the watcher running, and a clock the test moves. */
function watchedPage(isPopup = false) {
  const listeners = new Map<string, Set<Listener>>();
  let now = 10_000;
  const context = vm.createContext({
    window: {
      addEventListener: (type: string, listener: Listener) => {
        listeners.set(type, (listeners.get(type) ?? new Set()).add(listener));
      },
      removeEventListener: (type: string, listener: Listener) => listeners.get(type)?.delete(listener),
    },
    performance: { now: () => now },
  });
  const reasons: string[] = [];
  const watch = () => void (vm.runInContext(buildTrustedInputWatcherScript(isPopup), context) as Promise<{ reason: string | null }>).then(({ reason }) => reason !== null && reasons.push(reason));
  watch();
  const input = (active: boolean, method?: string, params?: Record<string, unknown>) =>
    vm.runInContext(buildAgentInputWindowScript(active, method === undefined ? undefined : expectedInputEchoes(method, params)), context);
  return {
    pass: (ms: number) => (now += ms),
    /** The debugger left and came back: the page and its listeners are still there. */
    reattach: watch,
    /** One agent command, from its window to its release. */
    agent: (method: string, params?: Record<string, unknown>, during: () => void = () => {}) => {
      input(true, method, params);
      during();
      input(false);
    },
    window: input,
    /** A script writes the page anew, which ends every listener. */
    writeAnew: () => { listeners.clear(); vm.runInContext(LISTEN_AGAIN_SCRIPT, context); },
    run: (script: string) => vm.runInContext(script, context) as unknown,
    fire: (type: string, event: Record<string, unknown> = {}) => {
      for (const listener of [...(listeners.get(type) ?? [])]) listener({ type, isTrusted: true, ...event });
    },
    /** The control bar GOAT put on the page: what its presses are aimed at. */
    controlBar: () => vm.runInContext("globalThis.__goat2OverlayHost = { id: 'bar' }", context) as unknown,
    clickTakeOver: () => vm.runInContext("globalThis.__goat2ResolveYield('take_over_button')", context),
    watched: () => [...listeners].filter(([, all]) => all.size > 0).map(([type]) => type).sort(),
    yielded: async () => {
      await new Promise((resolve) => setImmediate(resolve));
      return reasons;
    },
  };
}

const press = (x: number, y: number) => ({ type: "mousePressed", x, y, button: "left", clickCount: 1 });

describe("the person taking over", () => {
  it("is a press or a key, never scrolling", async () => {
    const page = watchedPage();
    expect(page.watched()).toEqual(["keydown", "pointerdown"]);
    page.fire("wheel", { deltaY: 240 });
    expect(await page.yielded()).toEqual([]);
    page.fire("pointerdown", { isTrusted: false });
    expect(await page.yielded()).toEqual([]);
    page.fire("pointerdown", { clientX: 5, clientY: 5 });
    expect(await page.yielded()).toEqual(["trusted_click"]);
    expect(page.watched()).toEqual([]);
    // An element of the page with that id answers to the name.
    page.run("globalThis.__goat2StopWatching = { id: '__goat2StopWatching' }");
    page.reattach();
    expect(page.watched()).toEqual(["keydown", "pointerdown"]);
  });

  it("is scrolling too in a popup window, but not the agent's, and leaves a mark for when nobody listens", async () => {
    const page = watchedPage(true);
    page.agent("Input.dispatchMouseEvent", { type: "mouseWheel", x: 5, y: 5, deltaY: 50 }, () => page.fire("wheel", { clientX: 5, clientY: 5 }));
    expect([await page.yielded(), page.run("globalThis.__goat2PersonActed")]).toEqual([[], false]);
    page.fire("wheel", { clientX: 5, clientY: 5 });
    expect([await page.yielded(), page.run("globalThis.__goat2PersonActed")]).toEqual([["trusted_click"], true]);
    page.reattach();
    expect(page.run("globalThis.__goat2PersonActed")).toBe(false);
  });

  it("is noticed inside a frame, where the page does not see it", async () => {
    const [page, clock] = [watchedPage(), new FakeClock()];
    const onPerson = vi.fn();
    const frames = new FrameWatch({ clock, onPerson, evaluate: async (_tabId, script) => ({ result: { value: await page.run(script) } }) });
    const acts = async (type: string, event = {}) => { page.fire(type, event); await page.yielded(); return onPerson.mock.calls.length; };
    page.run("globalThis.__goat2StopWatching = { id: '__goat2StopWatching' }");
    void frames.watch(10, { frameId: "sub" });
    expect(await acts("pointerdown", { isTrusted: false })).toBe(0);
    // The agent's press and gesture, then a press of the person right behind it.
    for (const [method, params] of [["Input.dispatchMouseEvent", press(1, 1)], ["Input.synthesizeTapGesture", {}]] as const) {
      frames.agentStarts(10, expectedInputEchoes(method, params));
      expect(await acts("pointerdown")).toBe(0);
      frames.agentEnds(10);
      clock.advance(AGENT_INPUT_GRACE_MS);
    }
    expect(await acts("keydown")).toBe(1);
    // Heard once, and no more after the tab is let go.
    expect(await acts("keydown")).toBe(1);
    void frames.watch(10, { frameId: "sub" });
    frames.stop(10);
    expect(await acts("keydown")).toBe(1);
  });

  it("is not the agent's press after the debugger came back to the same page", async () => {
    const page = watchedPage();
    page.reattach();
    page.agent("Input.dispatchMouseEvent", press(40, 40), () => page.fire("pointerdown", { clientX: 40, clientY: 40 }));
    expect(await page.yielded()).toEqual([]);
    // Nor in a page that a script wrote anew just before the press arrived.
    page.agent("Input.dispatchMouseEvent", press(40, 40), () => { page.writeAnew(); page.fire("pointerdown", { clientX: 40, clientY: 40 }); });
    expect(await page.yielded()).toEqual([]);
    page.pass(AGENT_INPUT_ECHO_MS);
    page.fire("pointerdown", { clientX: 40, clientY: 40 });
    expect(await page.yielded()).toEqual(["trusted_click"]);
    page.writeAnew();
    expect(page.watched()).toEqual([]);
  });

  it("yields to a key press as well", async () => {
    const page = watchedPage();
    page.fire("keydown", { key: "a", code: "KeyA" });
    expect(await page.yielded()).toEqual(["trusted_click"]);
  });
});

describe("the Take over button", () => {
  it("names itself as the reason: the press that starts its click does not answer first", async () => {
    const page = watchedPage();
    const target = page.controlBar();
    page.fire("pointerdown", { target });
    page.fire("keydown", { target, key: "Enter", code: "Enter" });
    page.fire("keydown", { target, key: " ", code: "Space" });
    expect(await page.yielded()).toEqual([]);
    page.clickTakeOver();
    expect(await page.yielded()).toEqual(["take_over_button"]);
  });

  it("does not cover other keys, or an element of the page that has the bar's id", async () => {
    for (const event of [["keydown", { key: "a" }], ["pointerdown", { target: { id: "bar" } }]] as const) {
      const page = watchedPage();
      const target = page.controlBar();
      page.fire(event[0], { target, ...event[1] });
      expect(await page.yielded()).toEqual(["trusted_click"]);
    }
  });
});

describe("the agent's own input", () => {
  it("does not count while it is sent, nor when it arrives within the grace time after it", async () => {
    const page = watchedPage();
    page.agent("Input.dispatchMouseEvent", press(40, 50), () => page.fire("pointerdown", { clientX: 40, clientY: 50 }));
    page.agent("Input.dispatchMouseEvent", press(60, 70));
    page.pass(AGENT_INPUT_GRACE_MS - 1);
    page.fire("pointerdown", { clientX: 60, clientY: 70 });
    page.agent("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter" });
    page.pass(AGENT_INPUT_GRACE_MS - 1);
    page.fire("keydown", { key: "Enter", code: "Enter" });
    expect(await page.yielded()).toEqual([]);
    page.pass(AGENT_INPUT_GRACE_MS);
    page.fire("pointerdown", { clientX: 60, clientY: 70 });
    expect(await page.yielded()).toEqual(["trusted_click"]);
  });

  it("is told apart from the person's by what was sent, not only by time", async () => {
    // A key during a click, a second press after the one that was sent, and any press while the pointer only moves.
    for (const during of [
      (page: ReturnType<typeof watchedPage>) => page.agent("Input.dispatchMouseEvent", press(40, 50), () => page.fire("keydown", { key: "x" })),
      (page: ReturnType<typeof watchedPage>) => {
        page.agent("Input.dispatchMouseEvent", press(40, 50), () => page.fire("pointerdown", { clientX: 40, clientY: 50 }));
        page.fire("pointerdown", { clientX: 41, clientY: 50 });
      },
      (page: ReturnType<typeof watchedPage>) => page.agent("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1, y: 1 }, () => page.fire("pointerdown", { clientX: 1, clientY: 1 })),
    ]) {
      const page = watchedPage();
      during(page);
      expect(await page.yielded()).toEqual(["trusted_click"]);
    }
  });

  it("may arrive late when it is exactly what was sent, for a bounded time", async () => {
    const late = watchedPage();
    late.agent("Input.dispatchMouseEvent", press(40, 50));
    late.pass(AGENT_INPUT_GRACE_MS + 100);
    late.fire("pointerdown", { clientX: 41, clientY: 49 });
    expect(await late.yielded()).toEqual([]);
    for (const [ms, x] of [[AGENT_INPUT_GRACE_MS + 100, 300], [AGENT_INPUT_ECHO_MS + 1, 40]] as const) {
      const page = watchedPage();
      page.agent("Input.dispatchMouseEvent", press(40, 50));
      page.pass(ms);
      page.fire("pointerdown", { clientX: x, clientY: 50 });
      expect(await page.yielded()).toEqual(["trusted_click"]);
    }
    const key = watchedPage();
    key.agent("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "a", code: "KeyA" });
    key.pass(AGENT_INPUT_GRACE_MS + 100);
    key.fire("keydown", { key: "b", code: "KeyB" });
    expect(await key.yielded()).toEqual(["trusted_click"]);
  });

  it("covers gestures whose presses are not known, for the grace time only", async () => {
    const page = watchedPage();
    page.agent("Input.synthesizeTapGesture", { x: 5, y: 5, tapCount: 2 }, () => page.fire("pointerdown", { clientX: 5, clientY: 5 }));
    page.pass(AGENT_INPUT_GRACE_MS - 1);
    page.fire("pointerdown", { clientX: 5, clientY: 5 });
    expect(await page.yielded()).toEqual([]);
    page.pass(1);
    page.fire("pointerdown", { clientX: 5, clientY: 5 });
    expect(await page.yielded()).toEqual(["trusted_click"]);
  });

  it("holds the window open until the last overlapping command ends, and remembers a bounded number of presses", async () => {
    const page = watchedPage();
    page.window(true, "Input.dispatchMouseEvent", press(1, 1));
    page.window(true, "Input.dispatchMouseEvent", press(2, 2));
    page.window(false);
    page.pass(AGENT_INPUT_ECHO_MS * 2);
    page.fire("pointerdown", { clientX: 2, clientY: 2 });
    expect(await page.yielded()).toEqual([]);
    page.window(false);
    for (let i = 0; i < 500; i += 1) page.agent("Input.dispatchMouseEvent", press(i, i));
    for (let i = 0; i < 100; i += 1) page.fire("pointerdown", { clientX: 499, clientY: 499 });
    expect(await page.yielded()).toEqual(["trusted_click"]);
  });
});

describe("A person who takes over where the page does not show it", () => {
  /** A page with a frame, and one of another site: what waits in each, and where a person acted while nobody listened. */
  const makeFramed = (windowType?: "popup") => {
    const waiting = new Map<number, { readonly script: string; readonly answer: (type: string) => void }>();
    const acted = new Set<number>();
    /** The frame of the other site and a look into the page's own frame no longer answer. */
    const stuck = { is: false, page: false };
    const worlds: Record<string, number> = { main: 1, sub: 2, other: 3, empty: 4, late: 5 };
    const h = makeDebuggerHarness({
      isWatched: true,
      drivenTabs: new Set([10]),
      ...(windowType ? { windowType } : {}),
      sendCommandImpl: async (target, method, params) => {
        if (stuck.is && ((method === "Page.getFrameTree" && target.sessionId && params === undefined) || (params?.["contextId"] === 2 && !params["awaitPromise"]))) return new Promise(() => {});
        if (stuck.page && params?.["contextId"] === 1) return new Promise(() => {});
        if (method === "Page.getFrameTree") return { frameTree: target.sessionId ? { frame: { id: target.sessionId } } : { frame: { id: "main" }, childFrames: [{ frame: { id: "sub" } }] } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: worlds[String(params?.["frameId"])] };
        if (method === "Target.setAutoAttach" && !target.sessionId) h.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", { sessionId: "other", targetInfo: { targetId: "other", type: "iframe", url: "https://b.test/" } });
        if (method !== "Runtime.evaluate") return {};
        const [world, script] = [Number(params?.["contextId"]), String(params?.["expression"])];
        // A watcher that starts clears the mark, as in the page.
        if (params?.["awaitPromise"]) acted.delete(world);
        if (params?.["awaitPromise"]) return new Promise((resolve) => waiting.set(world, { script, answer: (type) => resolve({ result: { value: world === 1 ? { reason: type } : type } }) }));
        return { result: { value: script.includes("PersonActed === true") ? acted.has(world) : { pageKind: null, targetKind: null, hasSecretInputs: false } } };
      },
    });
    return { ...h, waiting, acted, stuck, tell: (method: string, params: Record<string, unknown>) => h.dbg.handleDebuggerEvent({ tabId: 10 }, method, params) };
  };

  it("listens again in a document that is new or was written anew, and no longer for the one before", async () => {
    const h = makeFramed();
    await h.dbg.attachTab(10);
    await h.clock.advanceAsync(0);
    const before = h.waiting.get(3);
    for (const [method, frame, heard] of [
      ["Page.frameNavigated", { id: "sub", parentId: "main" }, [2]], ["Page.documentOpened", { id: "sub", parentId: "main" }, [2]],
      ["Page.documentOpened", { id: "main" }, []], ["Page.frameNavigated", { id: "main" }, [1, 2, 3]], ["Page.frameNavigated", { id: "main" }, [2, 3]],
    ] as const) {
      h.waiting.clear();
      // The frames do not wait for a page that takes long to answer.
      h.stuck.page = heard.length === 2;
      h.tell(method, { frame });
      await h.clock.advanceAsync(0, 40);
      expect([...h.waiting.keys()].sort(), method + frame.id).toEqual(heard);
    }
    expect(h.sent.filter(({ params }) => String(params?.["expression"]).startsWith(LISTEN_AGAIN_SCRIPT))).toHaveLength(1);
    before?.answer("keydown");
    await h.clock.advanceAsync(0);
    expect(h.humanYield.isPaused(10)).toBe(false);
  });

  it("gives the tab to a person who acts in a frame of the page, of another site, an empty one or one that moves away, and tells the agent's press apart", async () => {
    for (const world of [2, 3, 4, 5]) {
      const h = makeFramed(world === 4 ? "popup" : undefined);
      await h.dbg.attachTab(10);
      h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameAttached", { frameId: "empty", parentFrameId: "main" });
      h.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", { sessionId: "late", targetInfo: { targetId: "late", type: "iframe", url: "https://c.test/" } });
      await h.clock.advanceAsync(0);
      expect([...h.waiting.values()].map(({ script }) => script.includes("wheel"))).toEqual(Array(5).fill(world === 4));
      await h.dbg.sendCommand(10, "Input.dispatchMouseEvent", { type: "mousePressed", x: 1, y: 1, button: "left" });
      h.waiting.get(world)?.answer("pointerdown");
      await h.clock.advanceAsync(0);
      expect(h.humanYield.isPaused(10)).toBe(false);
      h.waiting.get(world)?.answer("pointerdown");
      await h.clock.advanceAsync(1_000);
      expect([h.humanYield.getPauseState(10)?.reason, h.dbg.isAttached(10)], String(world)).toEqual(["trusted_click", false]);
    }
  });

  it("gives them the tab they used while it was released in the middle of a turn, and not once the turn is over or they gave it back", async () => {
    type Framed = ReturnType<typeof makeFramed>;
    const asks = (h: Framed) => h.tell("Page.javascriptDialogOpening", { type: "alert", message: "" });
    const show = (h: Framed, url: string) => { h.tabs.set(10, makeTab(10, url)); return h.dbg.handleTabUrlChanged(10, makeTab(10, url)); };
    const idle = (h: Framed) => h.clock.advanceAsync(IDLE_DETACH_MS + 1_000);
    const cases: Array<[world: number, isTheirs: boolean, before?: ((h: Framed) => unknown) | undefined, after?: (h: Framed) => unknown]> = [
      [1, true], [2, true], [3, true], [0, false],
      [1, false, undefined, (h) => h.dbg.notifyTurnEnded([10])],
      [1, false, undefined, (h) => h.dbg.notifyTurnEnded()],
      [1, false, undefined, (h) => h.dbg.dropHostCommands()],
      [1, false, async (h) => { await h.clock.advanceAsync(IDLE_DETACH_MS - 1); h.dbg.dropHostCommands(); await h.clock.advanceAsync(1_000); expect(h.dbg.isAttached(10)).toBe(false); }],
      // The person leaves a page GOAT may not drive after the turn, and the tab is attached again without being asked for.
      [1, false, async (h) => { await show(h, "chrome://settings"); await h.dbg.notifyTurnEnded([10]); await show(h, "https://app.example.com/"); await h.dbg.sendCommand(10, "Page.enable", {}, "other"); expect(h.dbg.isAttached(10)).toBe(true); }],
      [1, false, async (h) => { asks(h); await h.dbg.notifyTurnEnded([10]); await idle(h); h.tell("Page.javascriptDialogClosed", { result: true }); }],
      [1, false, undefined, async (h) => { await h.humanYield.triggerYield(10, "take_over_button"); h.humanYield.handBack(10); }],
      [0, false, undefined, (h) => { h.stuck.is = true; }],
    ];
    for (const [index, [world, isTheirs, before, after]] of cases.entries()) {
      const h = makeFramed();
      await (world === 3 ? h.dbg.sendCommand(10, "Page.getLayoutMetrics") : h.dbg.attachTab(10));
      await before?.(h);
      await idle(h);
      expect(h.dbg.isAttached(10), String(index)).toBe(false);
      h.acted.add(world);
      await after?.(h);
      const command = h.dbg.sendCommand(10, "Page.getLayoutMetrics");
      command.catch(() => {});
      if (h.stuck.is) for (let step = 0; step < 4; step += 1) await h.clock.advanceAsync(500);
      if (isTheirs) await expect(command, String(index)).rejects.toMatchObject({ code: "user_in_control", nothingSent: true });
      else await command;
      await h.clock.advanceAsync(1_000);
      expect([h.humanYield.isPaused(10), h.dbg.isAttached(10)], String(index)).toEqual([isTheirs, !isTheirs]);
    }
  });

  it("lets go of a tab that Chrome attached only after the computer slept", async () => {
    const h = makeDebuggerHarness();
    h.attachSpy.mockImplementationOnce(async () => h.clock.jumpWall(60_000));
    await expect(h.dbg.sendCommand(10, "Page.getLayoutMetrics")).rejects.toMatchObject({ code: "attach_failed", nothingSent: true });
    expect([h.detachSpy.mock.calls.length, h.dbg.isAttached(10)]).toEqual([1, false]);
    await h.dbg.sendCommand(10, "Page.getLayoutMetrics");
    expect(h.dbg.isAttached(10)).toBe(true);
  });
});
