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

describe("selectTextInNode", () => {
  it("releases its page object when the text is found, missing or the call fails", async () => {
    for (const outcome of ["ok", "not_found", "throw"]) {
      const { calls, helpers } = scripted(({ method }) => {
        if (method === "DOM.resolveNode") return { object: { objectId: "o-1" } };
        if (method === "Runtime.callFunctionOn" && outcome === "throw") throw new Error("gone");
        return { result: { value: outcome } };
      });
      await helpers.selectTextInNode("t", 5, { text: "x" });
      assert.deepEqual(calls.at(-1), { target: "top", method: "Runtime.releaseObject", params: { objectId: "o-1" } }, outcome);
    }
  });
});

describe("classifyEditableInput", () => {
  it("knows the editors that draw their own text surface, and an editor's search box is a plain input", async () => {
    for (const [marker, tagName, expected] of [
      [".ace_editor", "TEXTAREA", "rich_editor"], ["[data-lexical-editor]", "DIV", "rich_editor"], ["[data-slate-editor]", "DIV", "rich_editor"],
      [".DraftEditor-root", "DIV", "rich_editor"], [".ql-editor", "DIV", "rich_editor"], [".ace_editor", "INPUT", "native_input"], [".notes", "TEXTAREA", "native_textarea"],
    ] as const) {
      const el = { nodeType: 1, tagName, type: "text", closest: (selector: string) => (selector.split(",").includes(marker) ? {} : null) };
      const { helpers } = scripted(({ method, params }) => {
        if (method === "Runtime.evaluate" || method === "DOM.resolveNode") return { object: { objectId: "o" }, result: { objectId: "o" } };
        return method === "Runtime.callFunctionOn" ? { result: { value: runOn(el, params) } } : {};
      });
      assert.equal(await helpers.classifyEditableInput("t"), expected, `${marker} ${tagName}`);
    }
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
    const isMap = String(params["functionDeclaration"]).includes("getComputedStyle(this)");
    return { result: { value: isMap ? { x: 3, y: 4 } : (hits[target] ?? "visible") } };
  };
  return scripted(answer);
}

describe("probeClickTarget through nested frames", () => {
  it("tests every parent document from the top down, each at the point in its own viewport", async () => {
    const { calls, helpers } = nestedFrames({});
    assert.equal(await helpers.probeClickTarget("t", 7, { frameId: "leaf", point: { x: 50, y: 60 } }), "visible");
    const tests = calls.filter((c) => c.method === "Runtime.callFunctionOn" && !String(c.params["functionDeclaration"]).includes("getComputedStyle(this)"));
    assert.deepEqual(tests.map((c) => [c.params["objectId"], (c.params["arguments"] as Array<{ value: unknown }>).map((a) => a.value)]), [
      ["top:11", [50, 60]],
      ["mid:12", [3, 4]],
      ["leaf:7", [null, null]],
    ]);
  });

  it("stops at the first covered document, and falls back to the frame when a parent cannot be read", async () => {
    for (const covered of ["top", "mid", "leaf"]) {
      const { calls, helpers } = nestedFrames({ [covered]: "occluded" });
      assert.equal(await helpers.probeClickTarget("t", 7, { frameId: "leaf", point: { x: 50, y: 60 } }), "occluded", covered);
      if (covered === "top") assert.equal(calls.some((c) => c.params["objectId"] === "leaf:7"), false);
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
  it("types into the frame's own target only after an isolated world proved its origin", async () => {
    for (const [proven, expected] of [[origin, "ok"], ["https://other.example.test", "origin_mismatch"], [null, "origin_mismatch"], ["null", "origin_mismatch"]] as const) {
      const { calls, helpers } = nestedFrames({}, ({ method, params }) => {
        if (method !== "Runtime.callFunctionOn") return undefined;
        return { result: { value: String(params["functionDeclaration"]).includes("secretVal") ? "ok" : proven } };
      });
      assert.equal(await helpers.fillSecretField("t", 7, "pw", origin, "secret", "leaf"), expected, String(proven));
      const typed = calls.filter((c) => JSON.stringify(c.params).includes('"pw"'));
      assert.deepEqual(typed.map((c) => c.target), expected === "ok" ? ["leaf"] : [], "the secret goes nowhere else");
    }
  });

  const answering = (fill: Record<string, unknown>): Answer => ({ method, params }) => {
    if (method === "Runtime.evaluate") return { result: { objectId: "top:9" } };
    if (method !== "Runtime.callFunctionOn") return undefined;
    return String(params["functionDeclaration"]).includes("boundOrigin") ? fill : { result: { value: origin } };
  };

  it("proves the top document too, on the very object it then fills", async () => {
    for (const [node, frameId, object] of [[7, "top-id", "top:7"], [7, undefined, "top:7"], [undefined, undefined, "top:9"]] as const) {
      const { calls, helpers } = nestedFrames({}, answering({ result: { value: "ok" } }));
      assert.equal(await helpers.fillSecretField("t", node, "pw", origin, "secret", frameId), "ok");
      const steps = calls.map((c) => c.method);
      const typed = calls.findIndex((c) => JSON.stringify(c.params).includes('"pw"'));
      assert.equal(calls[typed]?.params["objectId"], object);
      assert.ok(steps.indexOf("Page.createIsolatedWorld") > steps.findIndex((m) => m === "DOM.resolveNode" || m === "Runtime.evaluate"), "the element is pinned before the proof");
      assert.ok(typed > steps.indexOf("Page.createIsolatedWorld"));
    }
    const { helpers } = nestedFrames({}, answering({}));
    assert.equal(await helpers.fillLoginFields("t", undefined, { password: "pw" }, origin, "leaf"), "field_mismatch", "a frame without a node");
  });

  it("never reports a fill that threw as one that typed nothing", async () => {
    const thrown = nestedFrames({}, answering({ exceptionDetails: { text: "Uncaught" }, result: { type: "object" } })).helpers;
    assert.equal(await thrown.fillSecretField("t", 7, "pw", origin), "unknown_after_effect");
    assert.equal(await thrown.fillLoginFields("t", 7, { password: "pw" }, origin), "unknown_after_effect");
    assert.equal(await thrown.fillCardFields("t", 7, { number: "42" }, origin), "unknown_after_effect");
    // The page goes away on the input: the script started, so the answer is still unknown.
    const gone = (when: "before" | "during") => nestedFrames({}, (call) => {
      if (call.method === "DOM.resolveNode" && call.params["executionContextId"] === undefined && when === "before") throw new Error("No node with given id found");
      if (call.method === "Runtime.callFunctionOn" && String(call.params["functionDeclaration"]).includes("boundOrigin")) throw new Error("Execution context was destroyed");
      return answering({})(call);
    }).helpers;
    assert.equal(await gone("during").fillSecretField("t", 7, "pw", origin), "unknown_after_effect");
    assert.equal(await gone("before").fillSecretField("t", 7, "pw", origin), "target_gone");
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

  it("arms and disarms the top target and the frame's own target", async () => {
    const h = session({});
    assert.equal(await h.run(), "unknown_after_effect", "no chooser opened after the click");
    assert.deepEqual(h.arms(), [["top", true], ["mid", true], ["top", false], ["mid", false]]);
    assert.ok(h.calls.findIndex((c) => c.target === "mid" && c.method === "Page.enable") < h.calls.findIndex((c) => c.target === "mid" && c.method === "Page.setInterceptFileChooserDialog"));
  });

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
