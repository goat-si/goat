// Security & concurrency guards for unfocused <webview> direct input: OOPIF isolation, unreachable refusal, admission race.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { GuestInputRefusedError } from "./automation/AutomationHeldInput.ts";
import { dispatchGuestDirectInput, type DirectKeyWebContents } from "./GuestDirectKeyInput.ts";

const makeGuest = (over: Partial<DirectKeyWebContents> = {}) => {
  const sentEvents: Electron.InputEvent[] = [];
  const insertedTexts: string[] = [];
  const wc: DirectKeyWebContents = {
    getType: () => "webview",
    isDestroyed: () => false,
    isFocused: () => false,
    focusedFrame: null,
    sendInputEvent: (event: Electron.InputEvent) => { sentEvents.push(event); },
    insertText: async (text: string) => { insertedTexts.push(text); },
    selectAll: () => undefined,
    undo: () => undefined,
    redo: () => undefined,
    delete: () => undefined,
    ...over,
  };
  return { wc, sentEvents, insertedTexts };
};

const focusedFrames = (chain: readonly string[]) => {
  const log: Array<{ target: string; method: string }> = [];
  const answer = (target: string) => async (method: string, params: Record<string, unknown> = {}) => {
    log.push({ target, method });
    if (method === "Runtime.evaluate") {
      const idx = target === "root" ? 0 : chain.indexOf(target) + 1;
      const focused = chain[idx];
      return params["returnByValue"] === true ? { result: { value: focused === undefined } } : { result: focused === undefined ? { subtype: "null" } : { objectId: focused } };
    }
    if (method === "DOM.describeNode") return { node: { frameId: params["objectId"] } };
    if (method === "Page.createIsolatedWorld") throw new Error("No frame for given id found");
    return {};
  };
  return {
    input: () => log.filter((each) => each.method.startsWith("Input.")),
    sendCdp: answer("root"),
    sendToFrame: (method: string, params: Record<string, unknown>, frameId: string) => answer(frameId)(method, params),
  };
};

describe("dispatchGuestDirectInput isolation & admission", () => {
  it("routes focused OOPIF input strictly to the OOPIF target and refuses unreachable frames or ended leases", async () => {
    const { wc, sentEvents, insertedTexts } = makeGuest();
    const frames = focusedFrames(["outer", "nested"]);
    assert.equal(await dispatchGuestDirectInput(wc, frames.sendCdp, "Input.insertText", { text: "한" }, undefined, frames.sendToFrame), true);
    assert.deepEqual(frames.input(), [{ target: "nested", method: "Input.insertText" }]);
    assert.deepEqual([sentEvents, insertedTexts], [[], []]);

    const blocked = focusedFrames(["blocked"]);
    const unreachable = async () => { throw new Error("Stale or disallowed frameId"); };
    await assert.rejects(dispatchGuestDirectInput(wc, blocked.sendCdp, "Input.insertText", { text: "a" }, undefined, unreachable), GuestInputRefusedError);
    const ended = new Error("lease ended");
    await assert.rejects(dispatchGuestDirectInput(wc, blocked.sendCdp, "Input.insertText", { text: "a" }, () => { throw ended; }, blocked.sendToFrame), ended);
    assert.deepEqual([insertedTexts, blocked.input()], [[], []]);
  });

  it("lets go of a key that is one character of several code points", async () => {
    const { wc, sentEvents } = makeGuest();
    const { sendCdp } = focusedFrames([]);
    for (const key of ["❤️", "🇰🇷", "👍🏽", "👨‍👩‍👧"]) {
      sentEvents.length = 0;
      assert.equal(await dispatchGuestDirectInput(wc, sendCdp, "Input.dispatchKeyEvent", { type: "keyDown", key, text: key }), true);
      assert.equal(await dispatchGuestDirectInput(wc, sendCdp, "Input.dispatchKeyEvent", { type: "keyUp", key }), true);
      assert.equal(sentEvents.map((event) => (event as { keyCode?: string }).keyCode).join(""), key);
    }
    await assert.rejects(dispatchGuestDirectInput(wc, sendCdp, "Input.dispatchKeyEvent", { type: "keyUp", key: "NoSuchKey" }), GuestInputRefusedError);
  });

  it("never sends a key whose sender stopped admitting it while the focus probe was answering", async () => {
    const { wc, sentEvents } = makeGuest();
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
    assert.deepEqual(sentEvents, []);
  });
});
