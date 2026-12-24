// Unit tests for unfocused <webview> direct widget key/text input and scroll fallback (BD-207, BD-215).
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import * as NodeVm from "node:vm";
import { GuestInputRefusedError } from "./automation/AutomationHeldInput.ts";
import {
  dispatchGuestDirectInput,
  isUnfocusedWebviewGuest,
  planGuestKeyboardEvents,
  scrollAtPointViaCdp,
  scrollOffsetsAtPointViaCdp,
  type DirectKeyWebContents,
} from "./GuestDirectKeyInput.ts";

describe("planGuestKeyboardEvents (BD-207)", () => {
  it("plans Enter keyDown as rawKeyDown + char('\\r') with skipIfUnhandled: true so forms submit", () => {
    const down = planGuestKeyboardEvents({
      type: "keyDown",
      key: "Enter",
      code: "Enter",
      text: "\r",
      modifiers: 0,
    });
    assert.deepEqual(down, {
      events: [
        { type: "rawKeyDown", keyCode: "Enter", modifiers: [], skipIfUnhandled: true },
        { type: "char", keyCode: "\r", modifiers: [], skipIfUnhandled: true },
      ],
      commands: [],
    });

    const up = planGuestKeyboardEvents({ type: "keyUp", key: "Enter", code: "Enter", modifiers: 0 });
    assert.deepEqual(up, {
      events: [{ type: "keyUp", keyCode: "Enter", modifiers: [], skipIfUnhandled: true }],
      commands: [],
    });
  });

  it("maps arrows, modifiers, printable keys, and safe edit commands while excluding clipboard commands", () => {
    const arrow = planGuestKeyboardEvents({ type: "keyDown", key: "ArrowDown", modifiers: 8 });
    assert.deepEqual(arrow?.events, [{ type: "rawKeyDown", keyCode: "Down", modifiers: ["shift"], skipIfUnhandled: true }]);

    const edit = planGuestKeyboardEvents({
      type: "rawKeyDown",
      key: "a",
      commands: ["selectAll", "copy", "paste", "deleteBackward"],
    });
    assert.deepEqual(edit?.commands, ["selectAll", "deleteBackward"]);
  });
});

describe("dispatchGuestDirectInput (BD-207)", () => {
  const makeGuest = (over: Partial<DirectKeyWebContents> = {}) => {
    const sentEvents: Electron.InputEvent[] = [];
    const insertedTexts: string[] = [];
    const wc: DirectKeyWebContents = {
      getType: () => "webview",
      isDestroyed: () => false,
      isFocused: () => false,
      focusedFrame: null,
      sendInputEvent: (event: Electron.InputEvent) => {
        sentEvents.push(event);
      },
      insertText: async (text: string) => {
        insertedTexts.push(text);
      },
      selectAll: mock.fn(),
      undo: mock.fn(),
      redo: mock.fn(),
      delete: mock.fn(),
      ...over,
    };
    return { wc, sentEvents, insertedTexts };
  };

  it("routes Enter and insertText via widget input on unfocused <webview> main/same-origin frames", async () => {
    const { wc, sentEvents, insertedTexts } = makeGuest();
    assert.equal(isUnfocusedWebviewGuest(wc), true);
    const cdpCalls: Array<{ method: string; params: Record<string, unknown> }> = [];
    const sendCdp = async (method: string, params: Record<string, unknown>) => {
      cdpCalls.push({ method, params });
      return { result: { value: true } };
    };

    const handledDown = await dispatchGuestDirectInput(wc, sendCdp, "Input.dispatchKeyEvent", {
      type: "keyDown",
      key: "Enter",
      text: "\r",
      modifiers: 0,
    });
    const handledUp = await dispatchGuestDirectInput(wc, sendCdp, "Input.dispatchKeyEvent", {
      type: "keyUp",
      key: "Enter",
      modifiers: 0,
    });
    const handledText = await dispatchGuestDirectInput(wc, sendCdp, "Input.insertText", {
      text: "경복궁 관람시간",
    });

    assert.equal(handledDown, true);
    assert.equal(handledUp, true);
    assert.equal(handledText, true);
    assert.deepEqual(sentEvents, [
      { type: "rawKeyDown", keyCode: "Enter", modifiers: [], skipIfUnhandled: true },
      { type: "char", keyCode: "\r", modifiers: [], skipIfUnhandled: true },
      { type: "keyUp", keyCode: "Enter", modifiers: [], skipIfUnhandled: true },
    ]);
    assert.deepEqual(insertedTexts, ["경복궁 관람시간"]);
    assert.ok(cdpCalls.some((c) => c.method === "Runtime.evaluate" && String(c.params["expression"]).includes("MessageChannel")));
  });

  it("falls back to CDP when webview is focused or focus is inside a cross-origin iframe", async () => {
    const focused = makeGuest({ isFocused: () => true, focusedFrame: {} as Electron.WebFrameMain });
    assert.equal(isUnfocusedWebviewGuest(focused.wc), false);
    assert.equal(
      await dispatchGuestDirectInput(focused.wc, async () => ({ result: { value: true } }), "Input.dispatchKeyEvent", {
        type: "keyDown",
        key: "Enter",
        text: "\r",
      }),
      false,
    );

    const crossOrigin = makeGuest();
    const handledCrossOrigin = await dispatchGuestDirectInput(
      crossOrigin.wc,
      async () => ({ result: { value: false } }),
      "Input.dispatchKeyEvent",
      { type: "keyDown", key: "Enter", text: "\r" },
    );
    assert.equal(handledCrossOrigin, false);
    assert.equal(crossOrigin.sentEvents.length, 0);
  });

  it("looks through open shadow roots for the focused iframe", () => {
    let probe = "";
    const { wc } = makeGuest();
    const frame = { tagName: "IFRAME", contentDocument: null };
    const inner = { tagName: "DIV", shadowRoot: { activeElement: frame } };
    const run = (activeElement: unknown) => NodeVm.runInNewContext(probe, { document: { activeElement } }) as unknown;
    return dispatchGuestDirectInput(wc, async (_method, params) => {
      probe ||= String(params["expression"]);
      return { result: { value: true } };
    }, "Input.insertText", { text: "a" }).then(() => {
      assert.equal(run({ tagName: "X-HOST", shadowRoot: { activeElement: inner } }), false);
      assert.equal(run({ tagName: "X-HOST", shadowRoot: { activeElement: { tagName: "INPUT" } } }), true);
      assert.equal(run({ tagName: "X-HOST", shadowRoot: { activeElement: { tagName: "IFRAME", contentDocument: { activeElement: { tagName: "INPUT" } } } } }), true);
      assert.equal(run({ tagName: "X-HOST", shadowRoot: null }), true);
    });
  });

  /** The guest's top document has an unreadable iframe focused; inProcess: the frame ids its own target can enter. */
  const focusedFrames = (chain: ReadonlyArray<string>, inProcess: ReadonlyArray<string> = []) => {
    const log: Array<{ readonly target: string; readonly method: string }> = [];
    const depthOf = (target: string, contextId: unknown): number => (typeof contextId === "number" ? contextId : target === "root" ? 0 : chain.indexOf(target) + 1);
    const answer = (target: string) => async (method: string, params: Record<string, unknown>): Promise<unknown> => {
      log.push({ target, method });
      if (method === "Runtime.evaluate") {
        const focused = chain[depthOf(target, params["contextId"])];
        return params["returnByValue"] === true ? { result: { value: focused === undefined } } : { result: focused === undefined ? { subtype: "null" } : { objectId: focused } };
      }
      if (method === "DOM.describeNode") return { node: { frameId: params["objectId"] } };
      if (method === "Page.createIsolatedWorld") {
        if (!inProcess.includes(String(params["frameId"]))) throw new Error("No frame for given id found");
        return { executionContextId: chain.indexOf(String(params["frameId"])) + 1 };
      }
      return {};
    };
    const input = () => log.filter((each) => each.method.startsWith("Input."));
    return { input, sendCdp: answer("root"), sendToFrame: (method: string, params: Record<string, unknown>, frameId: string) => answer(frameId)(method, params) };
  };

  it("sends text, keys and IME to the focused out-of-process iframe's own target, never to the root target", async () => {
    for (const [method, params] of [
      ["Input.insertText", { text: "한" }],
      ["Input.dispatchKeyEvent", { type: "keyDown", key: "q", text: "q" }],
      ["Input.imeSetComposition", { text: "하", selectionStart: 1, selectionEnd: 1 }],
    ] as const) {
      const { wc, sentEvents, insertedTexts } = makeGuest();
      const frames = focusedFrames(["outer", "nested"]);
      assert.equal(await dispatchGuestDirectInput(wc, frames.sendCdp, method, params, undefined, frames.sendToFrame), true);
      assert.deepEqual(frames.input(), [{ target: "nested", method }]);
      assert.deepEqual([sentEvents, insertedTexts], [[], []]);
    }
  });

  it("uses the guest's widget for a focused frame that shares its process", async () => {
    const { wc, insertedTexts } = makeGuest();
    const frames = focusedFrames(["same-site"], ["same-site"]);
    assert.equal(await dispatchGuestDirectInput(wc, frames.sendCdp, "Input.insertText", { text: "가" }, undefined, frames.sendToFrame), true);
    assert.deepEqual(insertedTexts, ["가"]);
    assert.deepEqual(frames.input(), []);
  });

  it("refuses input for a focused frame it cannot reach, and stops when the lease ended", async () => {
    const { wc, insertedTexts } = makeGuest();
    const frames = focusedFrames(["blocked"]);
    const unreachable = async () => { throw new Error("Stale or disallowed frameId"); };
    await assert.rejects(dispatchGuestDirectInput(wc, frames.sendCdp, "Input.insertText", { text: "a" }, undefined, unreachable), GuestInputRefusedError);
    const ended = new Error("lease ended");
    await assert.rejects(dispatchGuestDirectInput(wc, frames.sendCdp, "Input.insertText", { text: "a" }, () => { throw ended; }, frames.sendToFrame), ended);
    assert.deepEqual([insertedTexts, frames.input()], [[], []]);
  });

  it("refuses an IME preview and unmappable keys on an unfocused guest instead of handing them to CDP", async () => {
    const { wc, sentEvents, insertedTexts } = makeGuest();
    const frames = focusedFrames([]);
    const send = (method: string, params: Record<string, unknown>) => dispatchGuestDirectInput(wc, frames.sendCdp, method, params, undefined, frames.sendToFrame);
    await assert.rejects(send("Input.imeSetComposition", { text: "한", selectionStart: 1, selectionEnd: 1 }), GuestInputRefusedError);
    await assert.rejects(send("Input.dispatchKeyEvent", { type: "keyDown", key: "Process" }), GuestInputRefusedError);
    assert.equal(await send("Input.imeSetComposition", { text: "", selectionStart: 0, selectionEnd: 0 }), true, "clearing a composition that cannot exist");
    assert.deepEqual([sentEvents, insertedTexts, frames.input()], [[], [], []]);
    const focused = makeGuest({ isFocused: () => true, focusedFrame: {} as Electron.WebFrameMain });
    assert.equal(await dispatchGuestDirectInput(focused.wc, frames.sendCdp, "Input.imeSetComposition", { text: "한" }, undefined, frames.sendToFrame), false, "a focused guest takes CDP input");
  });
});

describe("scrollAtPointViaCdp (BD-215)", () => {
  it("evaluates inner-container-first scrollBy at (x, y) with rounded deltas", async () => {
    let seenExpr = "";
    const ok = await scrollAtPointViaCdp(
      async (method, params) => {
        assert.equal(method, "Runtime.evaluate");
        seenExpr = String(params["expression"]);
        return { result: { value: true } };
      },
      { x: 450.4, y: 770.2, deltaX: 0, deltaY: 360 },
    );
    assert.equal(ok, true);
    assert.ok(seenExpr.includes("elementFromPoint(450, 770)"));
    assert.ok(seenExpr.includes("const dx = 0, dy = 360;"));
    assert.ok(seenExpr.includes("window.scrollBy"));
  });
});

describe("scrollOffsetsAtPointViaCdp", () => {
  const isolated = (value: unknown, seen: Array<{ method: string; params: Record<string, unknown> }> = []) =>
    async (method: string, params: Record<string, unknown>) => {
      seen.push({ method, params });
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 9 };
      if (method === "Runtime.evaluate" && params["contextId"] === 9) return { result: { value } };
      throw new Error(`unexpected ${method}`);
    };

  it("reads the container offsets in an isolated world, bounded, and keeps only two finite numbers", async () => {
    const seen: Array<{ method: string; params: Record<string, unknown> }> = [];
    assert.deepEqual(await scrollOffsetsAtPointViaCdp(isolated([0, 1200], seen), { x: 500.6, y: 400.2 }), { left: 0, top: 1200 });
    const evaluate = seen.find((c) => c.method === "Runtime.evaluate");
    assert.equal(evaluate?.params["contextId"], 9, "never the page's own world");
    assert.equal(typeof evaluate?.params["timeout"], "number");
    assert.equal(evaluate?.params["awaitPromise"], false);
    assert.ok(String(evaluate?.params["expression"]).includes("elementFromPoint(501, 400)"));
    for (const value of [["x", 1], [1], [Number.NaN, 0], "1,2", null, { left: 1, top: 2 }]) {
      assert.equal(await scrollOffsetsAtPointViaCdp(isolated(value), { x: 1, y: 1 }), null);
    }
  });

  it("answers null without evaluating when the frame or the isolated world is missing, or the read throws", async () => {
    const calls: string[] = [];
    const noWorld = async (method: string) => {
      calls.push(method);
      return method === "Page.getFrameTree" ? { frameTree: { frame: { id: "main" } } } : {};
    };
    assert.equal(await scrollOffsetsAtPointViaCdp(noWorld, { x: 1, y: 1 }), null);
    assert.equal(calls.includes("Runtime.evaluate"), false);
    const thrown = async (method: string) => {
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 9 };
      return { exceptionDetails: { text: "Execution was terminated" } };
    };
    assert.equal(await scrollOffsetsAtPointViaCdp(thrown, { x: 1, y: 1 }), null);
  });

  it("B012: pierces nested open ShadowRoots and assignedSlots in both scrollAtPointViaCdp and scrollOffsetsAtPointViaCdp with bounded traversal", async () => {
    interface FakeNode {
      nodeType?: number;
      parentElement: FakeNode | null;
      parentNode: FakeNode | null;
      assignedSlot?: FakeNode | null;
      host?: FakeNode | null;
      shadowRoot?: { elementFromPoint: (x: number, y: number) => FakeNode | null } | null;
      overflowY?: string;
      overflowX?: string;
      scrollHeight?: number;
      clientHeight?: number;
      scrollWidth?: number;
      clientWidth?: number;
      scrollTop: number;
      scrollLeft: number;
      scrollBy?: (opts: { left?: number; top?: number; behavior?: string }) => void;
    }

    const body: FakeNode = { parentElement: null, parentNode: null, scrollTop: 0, scrollLeft: 0 };
    const docEl: FakeNode = { parentElement: null, parentNode: null, scrollTop: 0, scrollLeft: 0 };
    const outerHost: FakeNode = { parentElement: body, parentNode: body, scrollTop: 0, scrollLeft: 0 };
    const shadow1: FakeNode = { nodeType: 11, host: outerHost, parentElement: null, parentNode: null, scrollTop: 0, scrollLeft: 0 };
    const scrollBox: FakeNode = {
      parentElement: null,
      parentNode: shadow1,
      overflowY: "auto",
      overflowX: "hidden",
      scrollHeight: 2_000,
      clientHeight: 300,
      scrollWidth: 400,
      clientWidth: 400,
      scrollTop: 120,
      scrollLeft: 0,
      scrollBy({ left = 0, top = 0 }) {
        this.scrollLeft = Math.max(0, this.scrollLeft + left);
        this.scrollTop = Math.max(0, Math.min(1_700, this.scrollTop + top));
      },
    };
    const innerHost: FakeNode = { parentElement: scrollBox, parentNode: scrollBox, scrollTop: 0, scrollLeft: 0 };
    const shadow2: FakeNode = { nodeType: 11, host: innerHost, parentElement: null, parentNode: null, scrollTop: 0, scrollLeft: 0 };
    const slotEl: FakeNode = { parentElement: null, parentNode: shadow2, scrollTop: 0, scrollLeft: 0 };
    const leafInShadow2: FakeNode = { parentElement: null, parentNode: shadow2, assignedSlot: slotEl, scrollTop: 0, scrollLeft: 0 };
    outerHost.shadowRoot = { elementFromPoint: () => innerHost };
    innerHost.shadowRoot = { elementFromPoint: () => leafInShadow2 };

    let windowScrollY = 0;
    const makeSandbox = () => ({
      document: {
        body,
        documentElement: docEl,
        elementFromPoint: () => outerHost,
      },
      window: {
        get scrollX() { return 0; },
        get scrollY() { return windowScrollY; },
        scrollBy: ({ top = 0 }: { top?: number }) => { windowScrollY += top; },
      },
      getComputedStyle: (el: FakeNode) => ({
        overflowY: el.overflowY ?? "visible",
        overflowX: el.overflowX ?? "visible",
      }),
    });

    // 1. scrollOffsetsAtPointViaCdp reads inner shadow scrollBox offsets (not [0, 0])
    const offsetsBefore = await scrollOffsetsAtPointViaCdp(
      async (method, params) => {
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 7 };
        if (method === "Runtime.evaluate") {
          return { result: { value: NodeVm.runInNewContext(String(params["expression"]), makeSandbox()) } };
        }
        throw new Error(`unexpected ${method}`);
      },
      { x: 200, y: 200 },
    );
    assert.deepEqual(offsetsBefore, { left: 0, top: 120 });

    // 2. scrollAtPointViaCdp scrolls scrollBox inside open ShadowRoot without scrolling window
    const scrolled = await scrollAtPointViaCdp(
      async (method, params) => {
        assert.equal(method, "Runtime.evaluate");
        return { result: { value: NodeVm.runInNewContext(String(params["expression"]), makeSandbox()) } };
      },
      { x: 200, y: 200, deltaX: 0, deltaY: 250 },
    );
    assert.equal(scrolled, true);
    assert.equal(scrollBox.scrollTop, 370);
    assert.equal(windowScrollY, 0);
  });
});

describe("dispatchGuestDirectInput admission", () => {
  it("never sends a key whose sender stopped admitting it while the focus probe was answering", async () => {
    const sent: unknown[] = [];
    const wc: DirectKeyWebContents = {
      getType: () => "webview",
      isDestroyed: () => false,
      isFocused: () => false,
      focusedFrame: null,
      sendInputEvent: (event: Electron.InputEvent) => {
        sent.push(event);
      },
      insertText: async () => undefined,
      selectAll: () => undefined,
      undo: () => undefined,
      redo: () => undefined,
      delete: () => undefined,
    };
    let answerProbe: () => void = () => undefined;
    let admitted = true;
    const refusedError = new Error("lease ended");
    let probes = 0;
    const sendCdp = async () => {
      if (probes++ === 0) await new Promise<void>((resolve) => (answerProbe = resolve));
      return { result: { value: true } };
    };
    const dispatched = dispatchGuestDirectInput(wc, sendCdp, "Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", text: "\r", modifiers: 0 }, () => {
      if (!admitted) throw refusedError;
    });
    await new Promise<void>((resolve) => setImmediate(resolve));
    admitted = false;
    answerProbe();
    await assert.rejects(dispatched, refusedError);
    assert.deepEqual(sent, []);
  });
});
