// Capture-time redaction (lane P3-B plan 2a, Revision A2): main decides with @goat2/secret-redaction only, masks
// stay until a frame is verified, a mask that does not hold refuses the capture, everything is undone. The in-page
// helper itself runs in the Electron smoke; here the fake CDP of test-fixtures/captureTestkit.ts answers for it.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import { decideFrame, prepareCaptureRedaction, CAPTURE_TEXT_BUDGET_BYTES, type RedactionDebuggee } from "./CaptureRedaction.ts";
import { captureRedactionPage, type CollectedFrame, type FrameVerification } from "./captureRedactionPage.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { AsyncLock } from "./asyncLock.ts";
import { makeFakeCdp, type FakeFrame, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";

const field = (index: number, attributes: Partial<CollectedFrame["fields"][number]>, value: string) => ({
  index,
  type: "text",
  autocomplete: null,
  name: null,
  id: null,
  ...attributes,
  value,
});

const prepare = (cdp: ReturnType<typeof makeFakeCdp>, logs: string[] = []) =>
  prepareCaptureRedaction({
    debuggee: cdp.debuggee,
    tabId: "tab_1",
    webContentsId: 42,
    log: (line) => logs.push(line),
    token: "t0",
  });

describe("decideFrame", () => {
  it("masks secret fields and secret values and shows the rest", () => {
    const decision = decideFrame({
      fields: [
        field(0, { type: "password" }, "hunter2"),
        field(1, { autocomplete: "one-time-code" }, "123456"),
        field(2, { type: "select-one", autocomplete: "cc-exp" }, "12/29"),
        field(3, { name: "api_key" }, "xyz"),
        field(4, {}, "sk-live0123456789abcdefXYZ"),
        field(5, {}, "visible-text"),
        field(6, { id: "searchbox", type: "search" }, "cats"),
      ],
      texts: [],
      used: 0,
      overflow: false,
    });
    assert.deepEqual(decision.show, [5, 6]);
  });

  it("masks a text node holding a Bearer token and leaves ordinary text", () => {
    const decision = decideFrame({
      fields: [],
      texts: [
        { index: 0, text: "Welcome back" },
        { index: 1, text: "Authorization: Bearer abcdefghijkl0123" },
        { index: 2, text: "curl -H 'x' Bearer abcdefghijklmnop" },
        { index: 3, text: "token sk-live0123456789abcdefXYZ here" },
      ],
      used: 0,
      overflow: false,
    });
    assert.deepEqual(decision.mask, [1, 2, 3]);
    assert.equal(decision.maskAllText, false);
  });

  it("masks every text-bearing element once the text budget ran out", () => {
    assert.equal(decideFrame({ fields: [], texts: [], used: CAPTURE_TEXT_BUDGET_BYTES, overflow: true }).maskAllText, true);
  });

  it("masks non-sensitive fields and text nodes echoing thread-filled secrets (R1-P1-1)", () => {
    const decision = decideFrame(
      {
        fields: [
          field(0, { type: "text", name: "notes" }, "my-thread-secret-9988"),
          field(1, { type: "text", name: "memo" }, "prefix my-thread-secret-9988 suffix"),
          field(2, { type: "text", name: "safe" }, "ordinary value"),
        ],
        texts: [
          { index: 0, text: "Safe paragraph" },
          { index: 1, text: "Echoed: my-thread-secret-9988" },
        ],
        used: 0,
        overflow: false,
      },
      { filledSecrets: ["my-thread-secret-9988"] },
    );
    assert.deepEqual(decision.show, [2]);
    assert.deepEqual(decision.mask, [1]);
  });
});

describe("prepareCaptureRedaction", () => {
  it("reuses the initial document snapshot during setup but rescans at the capture verification boundary", async () => {
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, shadowRoots: [55] }] });
    const redaction = await prepare(cdp);
    const scans = () => cdp.commands.filter((command) => command.method === "DOM.getDocument").length;
    assert.equal(scans(), 1);
    await redaction.verify();
    assert.equal(scans(), 2);
    await redaction.cleanup();
  });
  it("installs, collects, applies the shared decision and verifies every frame, then undoes everything", async () => {
    const cdp = makeFakeCdp({
      frames: [{ ...TOP_FRAME, fields: [{ type: "password", value: "hunter2" }, { value: "visible-text" }], shadowRoots: [55] }],
    });
    const redaction = await prepare(cdp);
    const top = cdp.helperCalls.filter((call) => call.frameId === "top").map((call) => call.method);
    // Verification looks for shadow roots again (a repeat is a no-op in the page) before it checks.
    assert.deepEqual(top, ["addRoot", "collect", "apply", "addRoot", "verify"]);
    assert.deepEqual(cdp.helperCalls.find((call) => call.method === "collect")?.args, [CAPTURE_TEXT_BUDGET_BYTES]);
    assert.deepEqual(cdp.helperCalls.find((call) => call.method === "apply")?.args, [{ show: [1], mask: [], maskAllText: false }]);
    assert.deepEqual(cdp.nodeCalls[0], { frameId: "top", method: "addRoot", backendNodeId: 55 });
    assert.deepEqual(cdp.autoAttachCalls(), [{ autoAttach: true, sessionId: undefined }]);

    await redaction.verify();
    await redaction.cleanup();
    assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup");
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
    assert.equal(cdp.listenerCount(), 0);
    assert.ok(cdp.methods().includes("DOM.disable"));
  });

  it("keeps a frame's element hidden until that frame was masked and verified", async () => {
    const frames: FakeFrame[] = [
      TOP_FRAME,
      { frameId: "same-process", parentId: "top", ownerBackendNodeId: 70, texts: ["inner"] },
      { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, fields: [{ type: "password", value: "x" }] },
      { frameId: "unscriptable", parentId: "top", ownerBackendNodeId: 72, failInstall: true },
    ];
    const cdp = makeFakeCdp({
      frames,
      childSessions: [{ sessionId: "S1", targetId: "oopif", parentFrameId: "top" }],
    });
    const logs: string[] = [];
    const redaction = await prepare(cdp, logs);
    const order = cdp.helperCalls.map((call) => `${call.frameId}:${call.method}`);
    const verifiedAt = (frameId: string) => order.indexOf(`${frameId}:verify`);
    const ownerShownAt = (backendNodeId: number) =>
      cdp.helperCalls.findIndex((call) => call.method === "showOwner" && call.args[0] === backendNodeId);
    assert.ok(verifiedAt("same-process") >= 0 && ownerShownAt(70) > verifiedAt("same-process"));
    // The cross-process frame was reached through its own flattened session and verified there.
    assert.ok(cdp.commands.some((command) => command.method === "Page.getFrameTree" && command.sessionId === "S1"));
    assert.ok(verifiedAt("oopif") >= 0 && ownerShownAt(71) > verifiedAt("oopif"));
    // Every owner is shown from the parent frame's world.
    assert.deepEqual(
      cdp.nodeCalls.filter((call) => call.method === "showOwner").map((call) => call.frameId),
      ["top", "top"],
    );
    // A frame that cannot be scripted stays hidden (no show for its element), and the capture still goes on.
    assert.equal(ownerShownAt(72), -1);
    assert.ok(logs.some((line) => line.includes("unscriptable stays hidden")));
    await redaction.cleanup();
    assert.ok(cdp.commands.some((command) => command.method === "Target.detachFromTarget" && command.params["sessionId"] === "S1"));
  });

  it("reports a plain page as not sensitive and a page with a password field, secret text or an unchecked frame as sensitive (poster privacy)", async () => {
    const plain = await prepare(makeFakeCdp({ frames: [TOP_FRAME] }));
    assert.equal(plain.sensitive(), false);
    await plain.cleanup();

    const password = await prepare(makeFakeCdp({ frames: [{ ...TOP_FRAME, fields: [{ type: "password", value: "" }, { value: "visible-text" }] }] }));
    assert.equal(password.sensitive(), true);
    await password.cleanup();

    const token = await prepare(makeFakeCdp({ frames: [{ ...TOP_FRAME, texts: ["Authorization: Bearer abcdefghijkl0123"] }] }));
    assert.equal(token.sensitive(), true);
    await token.cleanup();

    const unscriptable = await prepare(makeFakeCdp({
      frames: [TOP_FRAME, { frameId: "unscriptable", parentId: "top", ownerBackendNodeId: 72, failInstall: true }],
    }));
    assert.equal(unscriptable.sensitive(), true);
    await unscriptable.cleanup();

    const signIn = await prepare(makeFakeCdp({
      frames: [TOP_FRAME, { frameId: "login", parentId: "top", ownerBackendNodeId: 73, url: "https://accounts.google.com/signin" }],
    }));
    assert.equal(signIn.sensitive(), true);
    await signIn.cleanup();
  });

  it("splits the text budget across frames", async () => {
    const cdp = makeFakeCdp({
      frames: [{ ...TOP_FRAME, texts: ["abcd"] }, { frameId: "child", parentId: "top", ownerBackendNodeId: 9 }],
    });
    await (await prepare(cdp)).cleanup();
    const budgets = cdp.helperCalls.filter((call) => call.method === "collect").map((call) => call.args[0]);
    assert.deepEqual(budgets, [CAPTURE_TEXT_BUDGET_BYTES, CAPTURE_TEXT_BUDGET_BYTES - 4]);
  });

  it("refuses when a mask does not hold and still undoes everything", async () => {
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, verify: [{ ok: false, forced: 1, failures: 1 }] }] });
    await assert.rejects(prepare(cdp), (error: unknown) => {
      assert.ok(error instanceof PreviewCaptureRedactionError);
      assert.equal(error.reason, "verification-mismatch");
      return true;
    });
    assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup");
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
    assert.equal(cdp.listenerCount(), 0);
  });

  it("refuses when the top frame cannot be masked", async () => {
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, failInstall: true }] });
    await assert.rejects(prepare(cdp), (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "mask-failed");
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
  });

  it("refuses at the last check when a mask stopped holding after it was first verified", async () => {
    const cdp = makeFakeCdp({
      frames: [{ ...TOP_FRAME, verify: [{ ok: true, forced: 0, failures: 0 }, { ok: false, forced: 1, failures: 1 }] }],
    });
    const redaction = await prepare(cdp);
    await assert.rejects(redaction.verify(), (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch");
    await redaction.cleanup();
  });

  it("refuses when a shown frame lost its masks (it navigated) after it was verified", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME, { frameId: "child", parentId: "top", ownerBackendNodeId: 9 }] });
    const redaction = await prepare(cdp);
    assert.ok(cdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 9));
    cdp.loseContext("child");
    await assert.rejects(redaction.verify(), (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch");
    await redaction.cleanup();
  });

  it("keeps an unshown subframe failing verify() hidden without refusing the top-page capture", async () => {
    const cdp = makeFakeCdp({
      frames: [
        TOP_FRAME,
        { frameId: "hidden-iframe", parentId: "top", ownerBackendNodeId: 77, verify: [{ ok: false, forced: 1, failures: 1 }] },
      ],
    });
    const logs: string[] = [];
    const redaction = await prepare(cdp, logs);
    // Unshown iframe must never have its owner revealed, while top capture succeeds.
    assert.equal(
      cdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 77),
      false,
    );
    assert.ok(logs.some((line) => line.includes("hidden-iframe stays hidden")));
    await redaction.verify();
    await redaction.cleanup();
  });

  it("keeps a subframe whose showOwner failed hidden if it later fails verify() or loses context", async () => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, { frameId: "unshown-child", parentId: "top" }],
    });
    const logs: string[] = [];
    const redaction = await prepare(cdp, logs);
    assert.equal(
      cdp.nodeCalls.some((call) => call.method === "showOwner"),
      false,
    );
    cdp.setVerify("unshown-child", [{ ok: false, forced: 1, failures: 1 }]);
    await redaction.verify();
    cdp.loseContext("unshown-child");
    await redaction.verify();
    await redaction.cleanup();
  });

  it("still refuses if an already-shown subframe fails verify()", async () => {
    const cdp = makeFakeCdp({
      frames: [
        TOP_FRAME,
        {
          frameId: "shown-child",
          parentId: "top",
          ownerBackendNodeId: 88,
          verify: [
            { ok: true, forced: 0, failures: 0 },
            { ok: false, forced: 1, failures: 1 },
          ],
        },
      ],
    });
    const redaction = await prepare(cdp);
    assert.ok(cdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 88));
    await assert.rejects(
      redaction.verify(),
      (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch",
    );
    await redaction.cleanup();
  });

  it("tolerates a genuinely detached shown subframe (reason: remove) but still refuses a swapped subframe (reason: swap)", async () => {
    // 1. Genuinely removed subframe -> succeeds
    const removedCdp = makeFakeCdp({
      frames: [TOP_FRAME, { frameId: "ad-frame", parentId: "top", ownerBackendNodeId: 91 }],
    });
    const removedRedaction = await prepare(removedCdp);
    assert.ok(removedCdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 91));
    removedCdp.emit("Page.frameDetached", { frameId: "ad-frame", reason: "remove" });
    removedCdp.loseContext("ad-frame");
    await removedRedaction.verify();
    await removedRedaction.cleanup();

    // 2. Cross-process navigation swap -> MUST fail closed with verification-mismatch
    const swappedCdp = makeFakeCdp({
      frames: [TOP_FRAME, { frameId: "swap-frame", parentId: "top", ownerBackendNodeId: 92 }],
    });
    const swappedRedaction = await prepare(swappedCdp);
    assert.ok(swappedCdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 92));
    swappedCdp.emit("Page.frameDetached", { frameId: "swap-frame", reason: "swap" });
    swappedCdp.loseContext("swap-frame");
    await assert.rejects(
      swappedRedaction.verify(),
      (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch",
    );
    await swappedRedaction.cleanup();
  });

  it("skips user-agent shadow roots, skips unknown contentDocument, and re-checks dynamically removed shadow roots once", async () => {
    const baseCdp = makeFakeCdp({ frames: [TOP_FRAME] });
    let docCalls = 0;
    const adoptedIds: number[] = [];
    const wrappedDebuggee: RedactionDebuggee = {
      on: baseCdp.debuggee.on,
      off: baseCdp.debuggee.off,
      sendCommand: async (method, params, sessionId) => {
        if (method === "DOM.getDocument") {
          docCalls += 1;
          return {
            root: {
              backendNodeId: 1,
              shadowRoots: [
                { backendNodeId: 501, shadowRootType: "user-agent" },
                { backendNodeId: 502, shadowRootType: "open" },
                // 503 disappears on the second DOM.getDocument call (dynamically removed host)
                ...(docCalls === 1 ? [{ backendNodeId: 503, shadowRootType: "closed" }] : []),
              ],
              children: [
                // Unknown contentDocument (no matching frameId in frames) -> must NOT adopt into top frame
                {
                  backendNodeId: 600,
                  contentDocument: {
                    backendNodeId: 601,
                    shadowRoots: [{ backendNodeId: 602, shadowRootType: "open" }],
                  },
                },
              ],
            },
          };
        }
        if (method === "DOM.resolveNode") {
          const backendNodeId = (params as { backendNodeId?: number })?.backendNodeId;
          if (backendNodeId === 503) {
            throw new Error("No node with given id found");
          }
          if (typeof backendNodeId === "number") adoptedIds.push(backendNodeId);
        }
        return baseCdp.debuggee.sendCommand(method, params as Record<string, unknown>, sessionId);
      },
    };
    const logs: string[] = [];
    const redaction = await prepareCaptureRedaction({
      debuggee: wrappedDebuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: (line) => logs.push(line),
      token: "t0",
    });
    assert.ok(adoptedIds.includes(502), "real open shadow root must be adopted");
    assert.ok(!adoptedIds.includes(501), "user-agent shadow root must be skipped");
    assert.ok(!adoptedIds.includes(602), "unknown contentDocument shadow root must not be adopted into top frame");
    await redaction.cleanup();

    // Negative security test: if a shadow root STILL exists in fresh DOM.getDocument and fails adoption, top frame MUST fail closed!
    const failBaseCdp = makeFakeCdp({ frames: [TOP_FRAME] });
    const failWrappedDebuggee: RedactionDebuggee = {
      on: failBaseCdp.debuggee.on,
      off: failBaseCdp.debuggee.off,
      sendCommand: async (method, params, sessionId) => {
        if (method === "DOM.getDocument") {
          return {
            root: {
              backendNodeId: 1,
              shadowRoots: [{ backendNodeId: 701, shadowRootType: "closed" }],
            },
          };
        }
        if (method === "DOM.resolveNode" && (params as { backendNodeId?: number })?.backendNodeId === 701) {
          throw new Error("Cannot resolve persistent shadow root");
        }
        return failBaseCdp.debuggee.sendCommand(method, params as Record<string, unknown>, sessionId);
      },
    };
    await assert.rejects(
      prepareCaptureRedaction({
        debuggee: failWrappedDebuggee,
        tabId: "tab_1",
        webContentsId: 42,
        log: () => undefined,
        token: "t0",
      }),
      (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "mask-failed",
    );
  });
});

describe("captureRedactionPage in-page false-positive fixes and security invariants", () => {
  const createPageHarness = () => {
    const appliedCss: string[] = [];
    const observerCallbacks: Array<(records: unknown[]) => void> = [];
    class MockElement {
      tagName: string;
      id = "";
      attrs: Record<string, string> = {};
      isConnected = true;
      parentElement: MockElement | null = null;
      parentNode: MockElement | MockShadowRoot | null = null;
      childNodes: Array<MockElement | MockText> = [];
      _computed: Record<string, string> = {};
      _inlineStyle: Record<string, { value: string; priority: string }> = {};
      _rects: Array<unknown> = [{}];
      _transitionLocked = false;
      value = "";
      type = "text";
      style: { setProperty: (name: string, val: string, priority?: string) => void };
      constructor(tagName: string, opts?: { computed?: Record<string, string>; rects?: Array<unknown>; transitionLocked?: boolean; isConnected?: boolean }) {
        this.tagName = tagName;
        this._computed = { ...(opts?.computed ?? {}) };
        if (opts?.rects !== undefined) this._rects = opts.rects;
        if (opts?.transitionLocked !== undefined) this._transitionLocked = opts.transitionLocked;
        if (opts?.isConnected !== undefined) this.isConnected = opts.isConnected;
        this.style = {
          setProperty: (name: string, val: string, priority = "") => {
            this._inlineStyle[name] = { value: val, priority };
          },
        };
      }
      appendChild<T extends MockElement | MockText>(child: T): T {
        child.parentNode = this;
        if (child instanceof MockElement) child.parentElement = this;
        this.childNodes.push(child);
        return child;
      }
      getAttribute(name: string) {
        return name in this.attrs ? this.attrs[name]! : null;
      }
      setAttribute(name: string, val: string) {
        this.attrs[name] = val;
      }
      removeAttribute(name: string) {
        delete this.attrs[name];
      }
      hasAttribute(name: string) {
        return name in this.attrs;
      }
      matches(selector: string) {
        const lower = this.tagName.toLowerCase();
        return selector.split(",").map((s) => s.trim().toLowerCase()).includes(lower);
      }
      getClientRects() {
        return this._rects;
      }
      querySelectorAll() {
        return [];
      }
    }
    class MockHTMLElement extends MockElement {}
    class MockHTMLInputElement extends MockHTMLElement {}
    class MockHTMLTextAreaElement extends MockHTMLElement {}
    class MockHTMLSelectElement extends MockHTMLElement {}
    class MockSVGElement extends MockElement {}
    class MockText {
      nodeType = 3;
      nodeValue: string;
      parentNode: MockElement | MockShadowRoot | null = null;
      constructor(value: string) {
        this.nodeValue = value;
      }
    }
    class MockShadowRoot {
      host: MockElement;
      adoptedStyleSheets: unknown[] = [];
      elements: MockElement[] = [];
      constructor(host: MockElement) {
        this.host = host;
      }
      querySelectorAll(sel: string) {
        return queryList(this.elements, sel);
      }
      addEventListener() {}
      removeEventListener() {}
    }
    const queryList = (elements: MockElement[], sel: string): MockElement[] => {
      if (sel.includes("input")) return elements.filter((e) => ["INPUT", "TEXTAREA", "SELECT"].includes(e.tagName.toUpperCase()));
      if (sel.includes("iframe")) return elements.filter((e) => ["IFRAME", "FRAME", "OBJECT", "EMBED"].includes(e.tagName.toUpperCase()));
      const attrMatch = /^\[([^\]]+)\]$/.exec(sel);
      if (attrMatch) return elements.filter((e) => e.hasAttribute(attrMatch[1]!));
      return [];
    };
    const docElements: MockElement[] = [];
    const docTextNodes: MockText[] = [];
    class MockDocument {
      adoptedStyleSheets: unknown[] = [];
      querySelectorAll(sel: string) {
        return queryList(docElements, sel);
      }
      createTreeWalker(root: unknown) {
        const collected: MockText[] = [];
        const walk = (node: unknown) => {
          if (node instanceof MockText) collected.push(node);
          else if (node instanceof MockElement) for (const c of node.childNodes) walk(c);
          else if (node === doc) for (const t of docTextNodes) collected.push(t);
        };
        walk(root);
        let idx = 0;
        return { nextNode: () => collected[idx++] ?? null };
      }
      addEventListener() {}
      removeEventListener() {}
    }
    const doc = new MockDocument();
    const sandbox: Record<string, unknown> = {
      document: doc,
      Document: MockDocument,
      ShadowRoot: MockShadowRoot,
      DocumentFragment: class {},
      Element: MockElement,
      HTMLElement: MockHTMLElement,
      HTMLInputElement: MockHTMLInputElement,
      HTMLTextAreaElement: MockHTMLTextAreaElement,
      HTMLSelectElement: MockHTMLSelectElement,
      SVGElement: MockSVGElement,
      Node: { TEXT_NODE: 3 },
      NodeFilter: { SHOW_TEXT: 4 },
      TextEncoder,
      CSSStyleSheet: class {
        cssRules: Array<{ selectorText: string }> = [];
        replaceSync(text: string) {
          appliedCss.push(text);
        }
      },
      MutationObserver: class {
        constructor(cb: (records: unknown[]) => void) {
          observerCallbacks.push(cb);
        }
        observe() {}
        disconnect() {}
      },
      getComputedStyle: (el: MockElement) => {
        const prop = (name: string): string => {
          // Simulate CSS transition holding back masking unless transition: none !important is applied!
          if (el._transitionLocked && el._inlineStyle["transition"]?.value !== "none") {
            return el._computed[name] ?? "";
          }
          if (el._inlineStyle[name]?.value === "transparent") return "rgba(0, 0, 0, 0)";
          if (el._inlineStyle[name]?.value !== undefined) return el._inlineStyle[name]!.value;
          return el._computed[name] ?? "";
        };
        return {
          get display() {
            return el._computed["display"] ?? "block";
          },
          get visibility() {
            return prop("visibility") || "visible";
          },
          get textShadow() {
            return prop("text-shadow") || "none";
          },
          get fill() {
            return prop("fill");
          },
          get stroke() {
            return prop("stroke");
          },
          getPropertyValue: (name: string) => prop(name),
        };
      },
    };
    sandbox["globalThis"] = sandbox;
    const installer = NodeVm.runInNewContext(`(${captureRedactionPage.toString()})`, sandbox) as (
      showAttr: string,
      maskAttr: string,
      key: string,
    ) => boolean;
    assert.equal(installer("data-show", "data-mask", "testKey"), true);
    const helper = sandbox["testKey"] as {
      addRoot: (root: unknown) => boolean;
      collect: (budget: number) => CollectedFrame;
      apply: (decision: { show: number[]; mask: number[]; maskAllText: boolean }) => boolean;
      verify: () => FrameVerification;
      cleanup: () => boolean;
    };
    return {
      doc,
      docElements,
      docTextNodes,
      appliedCss,
      observerCallbacks,
      helper,
      MockElement,
      MockHTMLElement,
      MockHTMLInputElement,
      MockSVGElement,
      MockText,
      MockShadowRoot,
    };
  };

  it("A1: disables transitions/animations/forced-color-adjust in sheet and inline force masks", () => {
    const h = createPageHarness();
    assert.ok(h.appliedCss[0]?.includes("transition: none !important"));
    assert.ok(h.appliedCss[0]?.includes("animation: none !important"));
    assert.ok(h.appliedCss[0]?.includes("forced-color-adjust: none !important"));

    const input = new h.MockHTMLInputElement("INPUT", {
      computed: { "-webkit-text-fill-color": "rgb(0, 0, 0)", "text-shadow": "none", "-webkit-text-stroke-width": "0px" },
      transitionLocked: true,
    });
    const iframe = new h.MockHTMLElement("IFRAME", {
      computed: { visibility: "visible" },
      transitionLocked: true,
    });
    h.docElements.push(input, iframe);
    const res = h.helper.verify();
    assert.equal(res.ok, true);
    assert.equal(res.failures, 0);
    assert.equal(input._inlineStyle["transition"]?.value, "none");
    assert.equal(iframe._inlineStyle["transition"]?.value, "none");
    assert.equal(iframe._inlineStyle["animation"]?.value, "none");
    assert.equal(iframe._inlineStyle["forced-color-adjust"]?.value, "none");
  });

  it("A2 & A3: prunes detached shadow roots and skips non-flat-tree elements while failing closed on real visible or display:none flat-tree elements", () => {
    const h = createPageHarness();
    // Detached shadow root with an unmasked input
    const detachedHost = new h.MockHTMLElement("DIV", { isConnected: false });
    const detachedShadow = new h.MockShadowRoot(detachedHost);
    const detachedInput = new h.MockHTMLInputElement("INPUT", {
      computed: { "-webkit-text-fill-color": "rgb(255, 0, 0)" },
      isConnected: false,
    });
    detachedShadow.elements.push(detachedInput);
    h.helper.addRoot(detachedShadow);

    // Non-flat-tree element (display: "" and 0 client rects, e.g. inside display: none iframe or unslotted light DOM)
    const nonFlatInput = new h.MockHTMLInputElement("INPUT", {
      computed: { display: "", "-webkit-text-fill-color": "" },
      rects: [],
    });
    nonFlatInput.style.setProperty = () => {}; // even if inline style cannot change empty computed style
    h.docElements.push(nonFlatInput);

    const okRes = h.helper.verify();
    assert.equal(okRes.ok, true);
    assert.equal(okRes.failures, 0);
    assert.equal(detachedShadow.adoptedStyleSheets.length, 0, "detached shadow root sheet should be cleaned up when pruned");

    // Negative security test: real display: "none" flat-tree element that refuses inline masking MUST STILL fail closed!
    const flatDisplayNoneInput = new h.MockHTMLInputElement("INPUT", {
      computed: { display: "none", "-webkit-text-fill-color": "rgb(255, 0, 0)" },
      rects: [],
    });
    flatDisplayNoneInput.style.setProperty = () => {};
    h.docElements.push(flatDisplayNoneInput);
    const failRes = h.helper.verify();
    assert.equal(failRes.ok, false);
    assert.equal(failRes.failures, 1);
  });

  it("A4 & A5: masks and verifies SVGElement text and skips lowercase SVG metadata/style/title in collect and MutationObserver", () => {
    const h = createPageHarness();
    // Lowercase SVG tags (XML namespace!)
    const svgStyle = new h.MockSVGElement("style");
    const svgStyleText = svgStyle.appendChild(new h.MockText(".cls { fill: red; }"));
    const svgDesc = new h.MockSVGElement("desc");
    const svgDescText = svgDesc.appendChild(new h.MockText("Bearer secret-in-desc-1234567890"));
    const svgTitle = new h.MockSVGElement("title");
    const svgTitleText = svgTitle.appendChild(new h.MockText("Icon title"));
    const svgDefs = new h.MockSVGElement("defs");
    const defsNestedText = svgDefs.appendChild(new h.MockSVGElement("text", {
      computed: { fill: "rgb(0, 0, 0)", stroke: "none" },
    }));
    const defsTextNode = defsNestedText.appendChild(new h.MockText("sk-live-defs-use-secret-9999"));
    const visibleSvgText = new h.MockSVGElement("text", {
      computed: { fill: "rgb(0, 0, 0)", stroke: "none" },
    });
    const visibleTextNode = visibleSvgText.appendChild(new h.MockText("sk-live-secret-token-1234567890"));

    h.docTextNodes.push(svgStyleText, svgDescText, svgTitleText, defsTextNode, visibleTextNode);
    const collected = h.helper.collect(64 * 1024);
    // P0-2: <defs><text> (renderable via <use href>) MUST be collected and masked, never skipped!
    assert.deepEqual(
      Array.from(collected.texts, (t) => t.text),
      ["sk-live-defs-use-secret-9999", "sk-live-secret-token-1234567890"],
    );

    // Mask both <defs><text> and visible SVG <text> -> forceInline must work on SVGElement and verify via fill/stroke
    h.helper.apply({ show: [], mask: [0, 1], maskAllText: false });
    const res = h.helper.verify();
    assert.equal(res.ok, true);
    assert.equal(defsNestedText._inlineStyle["fill"]?.value, "transparent");
    assert.equal(visibleSvgText._inlineStyle["fill"]?.value, "transparent");
    assert.equal(visibleSvgText._inlineStyle["stroke"]?.value, "none");

    // P2-2: <foreignObject> inside SVG must verify HTML text properties, not just SVG fill/stroke!
    const foreignObj = new h.MockSVGElement("foreignObject", {
      computed: { fill: "rgba(0, 0, 0, 0)", stroke: "none", "-webkit-text-fill-color": "rgb(0, 0, 0)", "text-shadow": "none", "-webkit-text-stroke-width": "0px" },
    });
    foreignObj.style.setProperty = () => {};
    foreignObj.setAttribute("data-mask", "");
    h.docElements.push(foreignObj);
    const foreignFail = h.helper.verify();
    assert.equal(foreignFail.ok, false, "<foreignObject> with unmasked -webkit-text-fill-color must fail closed");
    h.docElements.pop();

    // Mutating <title>, <style>, SVG <desc> via MutationObserver must NOT add them to maskedElements
    const htmlTitle = new h.MockHTMLElement("TITLE", { computed: { "-webkit-text-fill-color": "rgb(0, 0, 0)" } });
    htmlTitle.style.setProperty = () => {};
    const htmlTitleText = htmlTitle.appendChild(new h.MockText("New Page Title"));
    h.observerCallbacks[0]?.([
      { type: "characterData", target: htmlTitleText, addedNodes: [] },
      { type: "characterData", target: svgStyleText, addedNodes: [] },
      { type: "childList", target: svgDesc, addedNodes: [svgDescText] },
    ]);
    assert.equal(htmlTitle.hasAttribute("data-mask"), false);
    assert.equal(svgStyle.hasAttribute("data-mask"), false);
    assert.equal(svgDesc.hasAttribute("data-mask"), false);
    const afterMutRes = h.helper.verify();
    assert.equal(afterMutRes.ok, true);

    // Negative security test: visible SVG <text> whose fill stays non-transparent MUST fail closed!
    const stubbornSvgText = new h.MockSVGElement("text", {
      computed: { fill: "rgb(255, 0, 0)", stroke: "none" },
    });
    stubbornSvgText.style.setProperty = () => {};
    stubbornSvgText.setAttribute("data-mask", "");
    h.docElements.push(stubbornSvgText);
    const failSvgRes = h.helper.verify();
    assert.equal(failSvgRes.ok, false);
    assert.equal(failSvgRes.failures, 1);
  });

  it("P0-3: refuses shown subframe on unknown detach reason, Page.frameNavigated-then-remove, and re-attached frameId", async () => {
    const child = {
      frameId: "child-p03",
      parentId: TOP_FRAME.frameId,
      ownerBackendNodeId: 801,
    };
    // 1. Missing/unknown detach reason must fail closed (strictly allowlist reason === "remove").
    const cdp1 = makeFakeCdp({ frames: [TOP_FRAME, child] });
    const r1 = await prepareCaptureRedaction({ debuggee: cdp1.debuggee, tabId: "t-p03-1", webContentsId: 1, log: () => {} });
    try {
      cdp1.emit("Page.frameDetached", { frameId: "child-p03" });
      cdp1.loseContext("child-p03");
      await assert.rejects(() => r1.verify(), (err: unknown) => err instanceof PreviewCaptureRedactionError && err.reason === "verification-mismatch");
    } finally {
      await r1.cleanup();
    }
    // 2. Shown subframe that navigates then detaches (reason: "remove") must still fail closed!
    const cdp2 = makeFakeCdp({ frames: [TOP_FRAME, child] });
    const r2 = await prepareCaptureRedaction({ debuggee: cdp2.debuggee, tabId: "t-p03-2", webContentsId: 1, log: () => {} });
    try {
      cdp2.emit("Page.frameNavigated", { frame: { id: "child-p03" } });
      cdp2.emit("Page.frameDetached", { frameId: "child-p03", reason: "remove" });
      cdp2.loseContext("child-p03");
      await assert.rejects(() => r2.verify(), (err: unknown) => err instanceof PreviewCaptureRedactionError && err.reason === "verification-mismatch");
    } finally {
      await r2.cleanup();
    }
    // 3. Page.frameAttached clears detachedFrames so a reused frameId that subsequently fails still refuses!
    const cdp3 = makeFakeCdp({ frames: [TOP_FRAME, child] });
    const r3 = await prepareCaptureRedaction({ debuggee: cdp3.debuggee, tabId: "t-p03-3", webContentsId: 1, log: () => {} });
    try {
      cdp3.emit("Page.frameDetached", { frameId: "child-p03", reason: "remove" });
      cdp3.emit("Page.frameAttached", { frameId: "child-p03" });
      cdp3.loseContext("child-p03");
      await assert.rejects(() => r3.verify(), (err: unknown) => err instanceof PreviewCaptureRedactionError && err.reason === "verification-mismatch");
    } finally {
      await r3.cleanup();
    }
  });

  it("BR-N1: tags subframe-navigated vs top-frame-navigated and keeps churning ad subframes opaquely masked without leaking pixels", async () => {
    const adChild: FakeFrame = {
      frameId: "ad-child",
      parentId: TOP_FRAME.frameId,
      url: "https://siape.veta.naver.com/ad",
      ownerBackendNodeId: 901,
    };
    // 1. Shown non-top subframe navigating throws verification-mismatch with subreason subframe-navigated + navigatedFrameIds.
    const cdp1 = makeFakeCdp({ frames: [TOP_FRAME, adChild] });
    const r1 = await prepare(cdp1);
    try {
      cdp1.emit("Page.frameNavigated", { frame: { id: "ad-child" } });
      await assert.rejects(
        () => r1.verify(),
        (err: unknown) =>
          err instanceof PreviewCaptureRedactionError &&
          err.reason === "verification-mismatch" &&
          err.subreason === "subframe-navigated" &&
          Array.isArray(err.navigatedFrameIds) &&
          err.navigatedFrameIds.includes("ad-child"),
      );
    } finally {
      await r1.cleanup();
    }

    // 2. Retry with keepHiddenFrameIds skips showOwner for non-sensitive ad subframe (0% unverified pixel leak) even if it keeps navigating.
    const cdp2 = makeFakeCdp({ frames: [TOP_FRAME, adChild] });
    const r2 = await prepareCaptureRedaction({
      debuggee: cdp2.debuggee,
      tabId: "tab_brn1_2",
      webContentsId: 42,
      log: () => {},
      token: "t2",
      keepHiddenFrameIds: ["ad-child"],
    });
    try {
      const showOwnerCalls = cdp2.nodeCalls.filter((c) => c.method === "showOwner");
      assert.equal(showOwnerCalls.length, 0, "keepHiddenFrameIds must keep ad subframe owner hidden behind parent mask");
      cdp2.emit("Page.frameNavigated", { frame: { id: "ad-child" } });
      await r2.verify();
    } finally {
      await r2.cleanup();
    }

    // 3. Top-frame navigation or active filledSecrets ALWAYS fails closed (never bypassed by keepHiddenFrameIds).
    const cdp3 = makeFakeCdp({ frames: [TOP_FRAME, adChild] });
    const r3 = await prepareCaptureRedaction({
      debuggee: cdp3.debuggee,
      tabId: "tab_brn1_3",
      webContentsId: 42,
      log: () => {},
      token: "t3",
      filledSecrets: ["top-secret-1234"],
      keepHiddenFrameIds: ["ad-child"],
    });
    try {
      const showOwnerCalls = cdp3.nodeCalls.filter((c) => c.method === "showOwner");
      assert.equal(showOwnerCalls.length, 1, "filledSecrets must disable keepHiddenFrameIds bypass");
      cdp3.emit("Page.frameNavigated", { frame: { id: "ad-child" } });
      await assert.rejects(
        () => r3.verify(),
        (err: unknown) =>
          err instanceof PreviewCaptureRedactionError &&
          err.reason === "verification-mismatch" &&
          err.subreason === "subframe-navigated",
      );
    } finally {
      await r3.cleanup();
    }

    const cdp4 = makeFakeCdp({ frames: [TOP_FRAME] });
    const r4 = await prepare(cdp4);
    try {
      cdp4.emit("Page.frameNavigated", { frame: { id: TOP_FRAME.frameId } });
      await assert.rejects(
        () => r4.verify(),
        (err: unknown) =>
          err instanceof PreviewCaptureRedactionError &&
          err.reason === "verification-mismatch" &&
          err.subreason === "top-frame-navigated",
      );
    } finally {
      await r4.cleanup();
    }
  });
});

describe("prepareCaptureRedaction with CDP commands that never answer", () => {
  // A cross-process ad frame that drops a CDP command mid-redirect used to hold the tab's capture lock and the
  // auto-attach hold until the tab closed. Every command is bounded now; each test fails as "wedged" without that.
  const FAST = { commandMs: 25, documentMs: 25 } as const;
  const settlesWithin = async <A>(ms: number, work: Promise<A>): Promise<A> => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([
        work,
        new Promise<never>((_resolve, reject) => {
          // discipline-allow: test-fixed-sleep watchdog only: turns a wedged capture into a failure, never read back
          timer = setTimeout(() => reject(new Error(`capture still pending after ${ms}ms (wedged)`)), ms);
        }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  };
  const OOPIF: FakeFrame = { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, texts: ["ad"] };
  const captureOnTab = (lock: AsyncLock, cdp: ReturnType<typeof makeFakeCdp>, logs: string[], token: string) =>
    lock.run(async () => {
      const redaction = await prepareCaptureRedaction({
        debuggee: cdp.debuggee,
        tabId: "tab_1",
        webContentsId: 42,
        log: (line) => logs.push(line),
        token,
        timeouts: FAST,
      });
      try {
        await redaction.verify();
        return "captured" as const;
      } finally {
        await redaction.cleanup();
      }
    });
  const rootAutoAttachOn = (cdp: ReturnType<typeof makeFakeCdp>) =>
    cdp.autoAttachCalls().filter((call) => call.autoAttach === true && call.sessionId === undefined).length;

  it("settles a capture whose nested auto-attach never answers, keeps that frame masked and frees the tab", async () => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, OOPIF],
      childSessions: [{ sessionId: "S1", targetId: "oopif", parentFrameId: "top" }],
      hang: new Set(["Target.setAutoAttach@S1"]),
    });
    const lock = new AsyncLock();
    const logs: string[] = [];

    assert.equal(await settlesWithin(2_000, captureOnTab(lock, cdp, logs, "w1")), "captured");
    assert.equal(lock.locked, false);
    // The silent session is never used again: its frame stays behind the parent's mask.
    assert.equal(cdp.nodeCalls.filter((call) => call.method === "showOwner").length, 0);
    assert.equal(cdp.commands.filter((command) => command.sessionId === "S1").length, 1);
    assert.ok(logs.some((line) => /Target\.setAutoAttach timed out after 25ms/u.test(line)), logs.join("\n"));
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
    assert.equal(cdp.listenerCount(), 0);

    // The next screenshot on the same tab runs its own auto-attach (the hold was released) and completes.
    assert.equal(await settlesWithin(2_000, captureOnTab(lock, cdp, logs, "w2")), "captured");
    assert.equal(rootAutoAttachOn(cdp), 2);
    assert.equal(lock.locked, false);
  });

  it("refuses a capture whose top-level auto-attach never answers and lets the next one succeed", async () => {
    const hang = new Set(["Target.setAutoAttach@"]);
    const cdp = makeFakeCdp({ frames: [TOP_FRAME], hang });
    const lock = new AsyncLock();
    const logs: string[] = [];

    await assert.rejects(
      settlesWithin(2_000, captureOnTab(lock, cdp, logs, "w1")),
      (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "mask-failed",
    );
    assert.equal(lock.locked, false);
    assert.equal(cdp.listenerCount(), 0);
    // Nothing was installed in a page that did not answer, and no pixels were allowed.
    assert.equal(cdp.helperCalls.length, 0);

    hang.clear();
    assert.equal(await settlesWithin(2_000, captureOnTab(lock, cdp, logs, "w2")), "captured");
    assert.equal(rootAutoAttachOn(cdp), 2);
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
  });

  it("asks every stalled cross-process frame at once, so stalls do not add up", async () => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, OOPIF, { frameId: "oopif2", parentId: "top", sessionId: "S2", ownerBackendNodeId: 72 }],
      childSessions: [
        { sessionId: "S1", targetId: "oopif", parentFrameId: "top" },
        { sessionId: "S2", targetId: "oopif2", parentFrameId: "top" },
      ],
      hang: new Set(["Target.setAutoAttach@S1", "Target.setAutoAttach@S2"]),
    });
    const nestedAsked = () =>
      cdp.autoAttachCalls().filter((call) => call.sessionId === "S1" || call.sessionId === "S2").length;
    let askedAtFirstTimeout: number | undefined;
    const redaction = await settlesWithin(
      2_000,
      prepareCaptureRedaction({
        debuggee: cdp.debuggee,
        tabId: "tab_1",
        webContentsId: 42,
        log: (line) => {
          if (askedAtFirstTimeout === undefined && line.includes("timed out")) askedAtFirstTimeout = nestedAsked();
        },
        token: "w1",
        timeouts: FAST,
      }),
    );
    await redaction.cleanup();
    assert.equal(askedAtFirstTimeout, 2);
    assert.equal(cdp.nodeCalls.filter((call) => call.method === "showOwner").length, 0);
  });

  it("bounds verify and cleanup commands too", async () => {
    const hang = new Set<string>();
    const cdp = makeFakeCdp({ frames: [TOP_FRAME], hang });
    const logs: string[] = [];
    const redaction = await prepareCaptureRedaction({
      debuggee: cdp.debuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: (line) => logs.push(line),
      token: "w1",
      timeouts: FAST,
    });
    // The page stops answering between masking and capture: verify refuses instead of waiting.
    hang.add("Runtime.evaluate@");
    hang.add("DOM.getDocument@");
    await assert.rejects(
      settlesWithin(2_000, redaction.verify()),
      (error: unknown) => error instanceof PreviewCaptureRedactionError,
    );
    hang.add("Runtime.releaseObjectGroup@");
    hang.add("Target.setAutoAttach@");
    hang.add("DOM.disable@");
    await settlesWithin(2_000, redaction.cleanup());
    assert.equal(cdp.listenerCount(), 0);
    assert.ok(logs.some((line) => line.includes("auto-attach not restored")), logs.join("\n"));

    // The hold is gone even though the restore did not answer: a later capture attaches again.
    hang.clear();
    const next = await prepareCaptureRedaction({ debuggee: cdp.debuggee, tabId: "tab_1", webContentsId: 42, log: () => {}, token: "w2", timeouts: FAST });
    await next.cleanup();
    assert.equal(rootAutoAttachOn(cdp), 2);
  });
});

describe("prepareCaptureRedaction when unmasking a frame does not answer", () => {
  // A deadline does not cancel a CDP command: a showOwner that timed out may still unhide the frame's element.
  const FAST = { commandMs: 25, documentMs: 25 } as const;
  const OOPIF: FakeFrame = { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, texts: ["ad"] };
  const setup = async (hang: Set<string>) => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, OOPIF],
      childSessions: [{ sessionId: "S1", targetId: "oopif", parentFrameId: "top" }],
      hang,
    });
    const redaction = await prepareCaptureRedaction({
      debuggee: cdp.debuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: () => {},
      token: "u1",
      timeouts: FAST,
    });
    return { cdp, redaction };
  };
  const refused = (error: unknown) =>
    error instanceof PreviewCaptureRedactionError &&
    error.reason === "verification-mismatch" &&
    error.subreason === "subframe-navigated";

  it("refuses the capture when a frame whose unmask timed out navigates", async () => {
    // The top session's only node call is the frame owner's showOwner (no shadow roots).
    const { cdp, redaction } = await setup(new Set(["Runtime.callFunctionOn@"]));
    try {
      cdp.emit("Page.frameNavigated", { frame: { id: "oopif" } });
      await assert.rejects(() => redaction.verify(), refused);
    } finally {
      await redaction.cleanup();
    }
  });

  it("refuses the capture when a frame whose unmask timed out stops verifying", async () => {
    const hang = new Set(["Runtime.callFunctionOn@"]);
    const { redaction } = await setup(hang);
    try {
      hang.add("Runtime.evaluate@S1");
      await assert.rejects(() => redaction.verify(), refused);
    } finally {
      await redaction.cleanup();
    }
  });
});

describe("prepareCaptureRedaction when a shown frame's shadow roots cannot be checked", () => {
  const FAST = { commandMs: 25, documentMs: 25 } as const;
  const SHOWN: FakeFrame = { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, shadowRoots: [81], texts: ["x"] };
  const setup = async (hang: Set<string>) => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, SHOWN],
      childSessions: [{ sessionId: "S1", targetId: "oopif", parentFrameId: "top" }],
      hang,
    });
    const redaction = await prepareCaptureRedaction({
      debuggee: cdp.debuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: () => {},
      token: "v1",
      timeouts: FAST,
    });
    assert.ok(cdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 71));
    return redaction;
  };

  for (const [what, command] of [
    ["the document read", "DOM.getDocument@S1"],
    ["the shadow root adoption", "Runtime.callFunctionOn@S1"],
  ] as const) {
    it(`refuses the capture when ${what} of a shown frame does not answer`, async () => {
      const hang = new Set<string>();
      const redaction = await setup(hang);
      try {
        hang.add(command);
        await assert.rejects(
          () => redaction.verify(),
          (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch",
        );
      } finally {
        await redaction.cleanup();
      }
    });
  }
});
