// Form helpers against scripted CDP targets: what is sent where, in which order, and what is cleaned up.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createAutomationDomHelpers, type LiveSession } from "./AutomationDomHelpers.ts";
import { uploadViaFileChooserIntercept, type FileChooserSession } from "./FileChooserAndInputs.ts";

interface Call {
  readonly target: string;
  readonly method: string;
  readonly params: Record<string, unknown>;
}
type Answer = (call: Call) => unknown;

function scripted(answer: Answer) {
  const calls: Call[] = [];
  const sender = (target: string) => async (method: string, params: Record<string, unknown> = {}) => {
    const call = { target, method, params };
    calls.push(call);
    return (await answer(call)) ?? {};
  };
  const helpers = createAutomationDomHelpers(async (_tabId, frameId): Promise<LiveSession> => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: sender(frameId ?? "top"),
    sendMain: sender("top"),
  }));
  return { calls, sender, helpers };
}

/** Runs the sent function on an element, as the page would. */
const runOn = (el: unknown, params: Record<string, unknown>): unknown => {
  const args = ((params["arguments"] as Array<{ value: unknown }> | undefined) ?? []).map((each) => each.value);
  return (new Function(`return (${String(params["functionDeclaration"])});`)() as (...values: unknown[]) => unknown).apply(el, args);
};

const field = (over: Record<string, unknown>) => ({
  nodeType: 1, isConnected: true, tagName: "INPUT", type: "text", value: "", options: [], getAttribute: () => null, dispatchEvent: () => true, ...over,
});

describe("probeElementState hashes", () => {
  it("are keyed per session and tab, and still tell equal values from changed ones", async () => {
    const el = field({ value: "Seoul" });
    const make = () => scripted(({ method, params }) => {
      if (method === "DOM.resolveNode") return { object: { objectId: "o" } };
      if (method === "Runtime.callFunctionOn") return { result: { value: runOn(el, params) } };
      return {};
    }).helpers;
    const hash = async (helpers: ReturnType<typeof make>, tab: string) => {
      const probe = await helpers.probeElementState(tab, 1);
      assert.ok(probe !== null && typeof probe === "object");
      assert.match(probe.valueHash ?? "", /^[0-9a-f]{16}$/);
      return probe.valueHash;
    };
    const [first, second] = [make(), make()];
    const seoul = await hash(first, "a");
    assert.equal(await hash(first, "a"), seoul);
    assert.notEqual(await hash(first, "b"), seoul, "another tab");
    assert.notEqual(await hash(second, "a"), seoul, "another session");
    el.value = "Busan";
    assert.notEqual(await hash(first, "a"), seoul);
  });
});

/** top > mid > leaf: hit answers per document; owners 11 (mid's iframe in top) and 12 (leaf's iframe in mid). */
function nestedFrames(hits: Readonly<Record<string, string>>, over: Answer = () => undefined) {
  const trees: Record<string, unknown> = {
    top: { frame: { id: "top-id" } },
    mid: { frame: { id: "mid", parentId: "top-id" } },
    leaf: { frame: { id: "leaf", parentId: "mid" } },
  };
  const answer: Answer = (call) => {
    const special = over(call);
    if (special !== undefined) return special;
    const { target, method, params } = call;
    if (method === "Page.getFrameTree") return { frameTree: trees[target] };
    if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
    if (method === "DOM.getFrameOwner") return { backendNodeId: params["frameId"] === "mid" ? 11 : 12 };
    if (method === "DOM.describeNode") return { node: { backendNodeId: Number(String(params["objectId"]).split(":")[1]) } };
    if (method === "DOM.resolveNode") return { object: { objectId: `${target}:${String(params["backendNodeId"])}` } };
    if (method === "DOM.getContentQuads") return { quads: [[0, 0, 20, 0, 20, 20, 0, 20]] };
    if (method !== "Runtime.callFunctionOn") return {};
    return { result: { value: { state: hits[target] ?? "visible", x: 3, y: 4 } } };
  };
  return scripted(answer);
}

describe("probeClickTarget through nested frames", () => {
  it("stops at the first covered document, and falls back to the frame when a parent cannot be read", async () => {
    for (const covered of ["top", "mid", "leaf"]) {
      const { helpers } = nestedFrames({ [covered]: "occluded" });
      assert.equal(await helpers.probeClickTarget("t", 7, { frameId: "leaf", point: { x: 50, y: 60 } }), "occluded", covered);
    }
    const unreadable = nestedFrames({}, ({ method }) => {
      if (method === "DOM.getFrameOwner") throw new Error("not in this target");
      return undefined;
    });
    assert.equal(await unreadable.helpers.probeClickTarget("t", 7, { frameId: "leaf", point: { x: 50, y: 60 } }), "visible");
  });
});

describe("credential fills in frames", () => {
  const origin = "https://app.example.test";
  // fill_fields.js checks the origin itself: DesktopFormsChromium.test.ts runs it against hostile documents.
  const answering = (reply: () => unknown): Answer => ({ method }) => (method === "Runtime.callFunctionOn" ? reply() : undefined);
  const filled = () => ({ result: { value: { delivery: "complete" } } });

  it("sends the secret once, into an isolated world of the frame that holds the field", async () => {
    for (const [node, frameId, target, object] of [[7, "leaf", "leaf", "leaf:7"], [7, "top-id", "top", "top:7"], [7, undefined, "top", "top:7"], [undefined, undefined, "top", undefined]] as const) {
      const { calls, helpers } = nestedFrames({}, answering(filled));
      assert.equal(await helpers.fillSecretField("t", node, "pw", origin, "secret", frameId), "ok");
      const typed = calls.filter((c) => JSON.stringify(c.params).includes('"pw"'));
      assert.deepEqual(typed.map((c) => [c.target, c.params["executionContextId"]]), [[target, 1]]);
      assert.deepEqual(typed[0]?.params["arguments"], [{ value: { kind: "secret", origin, value: "pw", ...(target === "leaf" ? { ancestors: [] } : {}) } }, ...(object ? [{ objectId: object }] : [])]);
    }
    const { helpers } = nestedFrames({}, answering(filled));
    assert.equal(await helpers.fillLoginFields("t", undefined, { password: "pw" }, origin, "leaf"), "field_mismatch", "a frame without a node");
  });

  it("sends no secret into a frame unless https pages of its own site are all around it", async () => {
    for (const [field, around, answer] of [
      [origin, ["https://example.test"], "ok"], [origin, ["https://www.example.test:8443", "https://example.test"], "ok"], [origin, ["http://example.test"], "top_origin_mismatch"],
      [origin, ["https://evil.test"], "top_origin_mismatch"], [origin, ["https://evil.test", "https://example.test"], "top_origin_mismatch"], [origin, ["null"], "top_origin_mismatch"],
      ["https://a.github.io", ["https://b.github.io"], "top_origin_mismatch"], ["https://192.0.2.1", ["https://198.51.2.1"], "top_origin_mismatch"],
    ] as const) {
      const { calls, helpers } = nestedFrames({}, ({ method, params }) => method !== "Runtime.callFunctionOn" ? undefined
        : JSON.stringify(params["arguments"]).includes('"pw"') ? filled() : { result: { value: { error: "top_origin_mismatch", ancestors: around } } });
      assert.equal(await helpers.fillSecretField("t", 7, "pw", field, "secret", "leaf"), answer, around.join());
      assert.equal(JSON.stringify(calls).includes('"pw"'), answer === "ok");
    }
  });

  it("never reports a fill that may have typed as one that typed nothing", async () => {
    const thrown = nestedFrames({}, answering(() => ({ exceptionDetails: { text: "Uncaught" }, result: { type: "object" } }))).helpers;
    assert.equal(await thrown.fillSecretField("t", 7, "pw", origin), "unknown_after_effect");
    assert.equal(await thrown.fillLoginFields("t", 7, { password: "pw" }, origin), "unknown_after_effect");
    assert.equal(await thrown.fillCardFields("t", 7, { number: "42" }, origin), "unknown_after_effect");
    const failing = (step: string, message: string) => nestedFrames({}, ({ method }) => {
      if (method === step) throw new Error(message);
      return undefined;
    }).helpers.fillSecretField("t", 7, "pw", origin);
    for (const gone of ["Execution context was destroyed", "Cannot find context with specified id"]) assert.equal(await failing("Runtime.callFunctionOn", gone), "unknown_after_effect");
    assert.equal(await failing("DOM.resolveNode", "No node with given id found"), "target_gone");
    assert.equal(await failing("DOM.resolveNode", "Node with given id does not belong to the document"), "origin_mismatch");
  });
});

describe("uploadViaFileChooserIntercept in a child frame", () => {
  const session = (hits: Readonly<Record<string, string>>, over: Answer = () => undefined) => {
    const { calls, sender } = nestedFrames(hits, over);
    const target: FileChooserSession = {
      isDestroyed: () => false, isDevToolsOpened: () => false, onMessage: () => undefined, offMessage: () => undefined, send: sender("mid"), sendMain: sender("top"),
    };
    const arms = () => calls.filter((c) => c.method === "Page.setInterceptFileChooserDialog").map((c) => [c.target, c.params["enabled"]]);
    const run = () => uploadViaFileChooserIntercept(target, 7, ["/tmp/a.txt"], { tabId: "t-frames", triggerFrameId: "mid", deadlineAt: performance.now() + 200 });
    return { calls, arms, run };
  };

  it("clicks nothing and disarms both when the frame's target cannot be armed", async () => {
    const h = session({}, ({ target, method, params }) => {
      if (target === "mid" && method === "Page.setInterceptFileChooserDialog" && params["enabled"] === true) throw new Error("no");
      return undefined;
    });
    assert.equal(await h.run(), "unavailable");
    assert.deepEqual(h.arms().slice(-2), [["top", false], ["mid", false]]);
    assert.equal(h.calls.some((c) => c.method === "Input.dispatchMouseEvent"), false);
  });

  it("lets go of the button and disarms every target when the tab goes back to the person in the middle", async () => {
    const { calls, sender } = nestedFrames({});
    let held = true;
    const gated = (send: ReturnType<typeof sender>): ReturnType<typeof sender> => (method, params) => {
      if (!held) return Promise.reject(new Error("The agent no longer holds this tab."));
      if (params?.["type"] === "mousePressed") held = false;
      return send(method, params);
    };
    const target: FileChooserSession = {
      isDestroyed: () => false, isDevToolsOpened: () => false, onMessage: () => undefined, offMessage: () => undefined,
      send: gated(sender("mid")), sendMain: gated(sender("top")), letGo: { send: sender("mid"), sendMain: sender("top") },
    };
    await uploadViaFileChooserIntercept(target, 7, ["/tmp/a.txt"], { tabId: "t-released", triggerFrameId: "mid", deadlineAt: performance.now() + 200 });
    assert.deepEqual(calls.filter((c) => c.method === "Input.dispatchMouseEvent").map((c) => c.params["type"]), ["mouseMoved", "mousePressed", "mouseReleased"]);
    assert.deepEqual(calls.filter((c) => c.method === "Page.setInterceptFileChooserDialog").map((c) => [c.target, c.params["enabled"]]), [["top", true], ["mid", true], ["top", false], ["mid", false]]);
  });

  it("refuses a covered trigger before scrolling, arming or clicking", async () => {
    const h = session({ top: "occluded" });
    assert.equal(await h.run(), "occluded");
    assert.equal(h.calls.some((c) => /scrollIntoView|setInterceptFileChooserDialog|dispatchMouseEvent/.test(c.method)), false);
  });
});
