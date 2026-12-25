import { strict as assert } from "node:assert";
import { test } from "node:test";
import { GuestInputRefusedError } from "./AutomationHeldInput.ts";
import { createAutomationLiveControl, type LiveViewInputEventPayload } from "./AutomationLiveControl.ts";

type Direct = (method: string, params: Record<string, unknown>, admit?: () => void) => Promise<boolean>;

/** A tab the remote person controls, with every input it got: "direct" or "cdp", in order. */
function controlled(options: { readonly direct?: Direct; readonly beforeSession?: () => Promise<void> } = {}) {
  const got: Array<readonly [string, string, unknown]> = [];
  const tab = { threadKey: "t", generation: 1, controller: "human", remoteHumanTakeover: true, authorizedLoopbackOrigin: null, inFlightAgentNavOrigin: null, closed: false };
  const settled: boolean[] = [];
  const marked: unknown[] = [];
  let marking = false;
  const session = {
    devtoolsOpen: () => false,
    send: async (method: string, params?: Record<string, unknown>) => { if (marking) marked.push(params?.["type"]); if (method.startsWith("Input.")) got.push(["cdp", method, params?.["type"] ?? params?.["text"]]); return {}; },
    onEvent: () => () => undefined,
    onDetach: () => () => undefined,
  };
  const live = createAutomationLiveControl({
    threadKey: "t",
    isDisposed: () => false,
    agentTabs: new Map([["tab", tab]]),
    getSession: async () => { await options.beforeSession?.(); return session; },
    emitState: () => undefined,
    tabs: {
      state: () => ({ tabId: "tab", controller: "agent" }),
      noteRemoteInput: () => (ok: boolean) => settled.push(ok),
      withRemotePointerInput: async (_tab: string, run: () => Promise<unknown>) => { marking = true; try { return await run(); } finally { marking = false; } },
      ...(options.direct ? {
        dispatchDirectInput: async (_tab: string, method: string, params: Record<string, unknown>, admit?: () => void) => {
          const delivered = await options.direct!(method, params, admit);
          if (delivered) got.push(["direct", method, params["type"] ?? params["text"]]);
          return delivered;
        },
      } : {}),
    },
  } as never);
  const input = (event: LiveViewInputEventPayload) => live.humanInput({ threadId: "t", tabId: "tab", generation: 1 }, event);
  return { got, tab, live, input, settled, marked };
}
const down = { type: "key", action: "down", key: "a", code: "KeyA", text: "a", modifiers: 0 } as const;
const up = { type: "key", action: "up", key: "a", code: "KeyA", modifiers: 0 } as const;
const text = { type: "text", text: "안녕" } as const;
const click = { type: "mouse", action: "down", x: 5, y: 6, button: "left", buttons: 1, clickCount: 1, modifiers: 0 } as const;

test("keys and text of the remote person go straight to an unfocused page, the mouse through CDP", async () => {
  const { got, input } = controlled({ direct: async (_method, _params, admit) => { admit?.(); return true; } });
  for (const event of [down, up, text, click]) assert.ok(!("kind" in (await input(event))));
  assert.deepEqual(got, [
    ["direct", "Input.dispatchKeyEvent", "keyDown"],
    ["direct", "Input.dispatchKeyEvent", "keyUp"],
    ["direct", "Input.insertText", "안녕"],
    ["cdp", "Input.dispatchMouseEvent", "mousePressed"],
  ]);
});

test("a focused page and a build without the direct path take them through CDP", async () => {
  for (const options of [{ direct: async () => false }, {}]) {
    const { got, input } = controlled(options);
    for (const event of [down, up, text]) assert.ok(!("kind" in (await input(event))));
    assert.deepEqual(got.map(([way]) => way), ["cdp", "cdp", "cdp"]);
  }
});

test("input the page cannot take is refused and never sent to the embedding window", async () => {
  const { got, input, live, settled } = controlled({ direct: async () => { throw new GuestInputRefusedError("Nothing was sent."); } });
  for (const event of [down, text]) {
    const refused = await input(event);
    assert.ok("kind" in refused && refused.reason === "unavailable", JSON.stringify(refused));
  }
  assert.deepEqual(settled, [false]);
  await live.humanReleaseControl({ threadId: "t", tabId: "tab", generation: 1 });
  assert.deepEqual(got, []);
});

test("nothing goes out once control was taken back while the input waited", async () => {
  for (const event of [down, up, text, click]) {
    // While the session answers.
    const early = controlled({ direct: async () => true, beforeSession: async () => { early.tab.remoteHumanTakeover = false; } });
    const refused = await early.input(event);
    assert.ok("kind" in refused && refused.reason === "not_in_control", JSON.stringify(refused));
    assert.deepEqual(early.got, []);
  }
  for (const delivers of [true, false]) {
    // While the direct path looks for the focused field: it asks once more, and the CDP fallback does too.
    const late = controlled({ direct: async (_method, _params, admit) => { late.tab.controller = "agent"; if (delivers) admit?.(); return false; } });
    const refused = await late.input(text);
    assert.ok("kind" in refused && refused.reason === "not_in_control", JSON.stringify(refused));
    assert.deepEqual(late.got, []);
  }
});

test("a held key is let go the way it was pressed, also after the takeover ended", async () => {
  const { got, input, live, tab } = controlled({ direct: async (_method, _params, admit) => { admit?.(); return true; } });
  await input(down);
  tab.remoteHumanTakeover = false;
  await live.releaseHeldOnLocalTakeover("tab");
  assert.deepEqual(got.map(([way, , type]) => [way, type]), [["direct", "keyDown"], ["direct", "keyUp"]]);
});

test("every pointer input goes out marked as the remote person's, the release of a held button too", async () => {
  const { got, input, live, marked } = controlled();
  await input(click);
  await input({ ...click, action: "up", buttons: 0 });
  await input({ type: "wheel", x: 5, y: 6, deltaX: 0, deltaY: 10, modifiers: 0 });
  await input(click);
  await live.releaseHeldOnLocalTakeover("tab");
  assert.deepEqual(got.map(([, , type]) => type), ["mousePressed", "mouseReleased", "mouseWheel", "mousePressed", "mouseReleased"]);
  assert.deepEqual(marked, got.map(([, , type]) => type), "preview/backgroundPointerGuard.ts would drop an unmarked press behind another window");
});
