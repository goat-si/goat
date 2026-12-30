// Runs the scripts humanYield.ts puts into a page: what counts as the person taking over, and what is only the agent's
// own input arriving.
import * as vm from "node:vm";
import { describe, expect, it } from "vitest";
import {
  AGENT_INPUT_ECHO_MS,
  AGENT_INPUT_GRACE_MS,
  buildAgentInputWindowScript,
  buildTrustedInputWatcherScript,
  expectedInputEchoes,
} from "../humanYield.ts";

type Listener = (event: Record<string, unknown>) => void;

/** A page with the watcher running, and a clock the test moves. */
function watchedPage() {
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
  const watch = () => void (vm.runInContext(buildTrustedInputWatcherScript(), context) as Promise<{ reason: string | null }>).then(({ reason }) => reason !== null && reasons.push(reason));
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
  });

  it("is not the agent's press after the debugger came back to the same page", async () => {
    const page = watchedPage();
    page.reattach();
    page.agent("Input.dispatchMouseEvent", press(40, 40), () => page.fire("pointerdown", { clientX: 40, clientY: 40 }));
    expect(await page.yielded()).toEqual([]);
    page.pass(AGENT_INPUT_ECHO_MS);
    page.fire("pointerdown", { clientX: 40, clientY: 40 });
    expect(await page.yielded()).toEqual(["trusted_click"]);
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
