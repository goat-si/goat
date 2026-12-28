// Capture-time redaction (lane P3-B plan 2a, Revision A2): main decides with @goat2/secret-redaction only, masks
// stay until a frame is verified, a mask that does not hold refuses the capture, everything is undone. The in-page
// helper itself runs in the Electron smoke; here the fake CDP of test-fixtures/captureTestkit.ts answers for it.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import { decideFrame, prepareCaptureRedaction, CAPTURE_TEXT_BUDGET_BYTES, type RedactionDebuggee } from "./CaptureRedaction.ts";
import { captureRedactionPage, type CollectedFrame, type FrameVerification } from "./captureRedactionPage.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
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
      { ...TOP_FRAME, origin: "https://page.test" },
      { frameId: "same-process", parentId: "top", ownerBackendNodeId: 70, texts: ["inner"] },
      { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, origin: "https://page.test", fields: [{ type: "password", value: "x" }] },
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

    // Observation detached a payment frame's session: no frame of its own here, only an iframe that stays masked.
    const detached = await prepare(makeFakeCdp({ frames: [{ ...TOP_FRAME, verify: [{ ok: true, forced: 0, failures: 0, hiddenOwners: 1 }] }] }));
    assert.equal(detached.sensitive(), true);
    await detached.cleanup();

    const signIn = await prepare(makeFakeCdp({
      frames: [TOP_FRAME, { frameId: "login", parentId: "top", ownerBackendNodeId: 73, url: "https://accounts.google.com/signin" }],
    }));
    assert.equal(signIn.sensitive(), true);
    await signIn.cleanup();
  });

  it("waits for the frozen page to be on screen before the pixels are taken, once", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME, { frameId: "child", parentId: "top", ownerBackendNodeId: 9 }] });
    const redaction = await prepare(cdp);
    const waits = () => cdp.helperCalls.filter((call) => call.method === "painted").map((call) => call.frameId);
    assert.deepEqual(waits(), []);
    await redaction.verify();
    assert.deepEqual(waits(), ["top", "child"]);
    await redaction.verify();
    assert.equal(waits().length, 2);
    await redaction.cleanup();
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

  it("B033 zero-DOM capture: never mutates attributes/styles/sheets and collects clipped rects for sensitive fields and unshown iframes", () => {
    const h = createPageHarness();
    assert.equal(h.appliedCss.length, 0, "capture mode must not inject CSSStyleSheets");

    const input = new h.MockHTMLInputElement("INPUT", {
      rects: [{ left: 10, top: 20, right: 110, bottom: 50 }],
    });
    const iframe = new h.MockHTMLElement("IFRAME", {
      rects: [{ left: 200, top: 20, right: 400, bottom: 120 }],
    });
    h.docElements.push(input, iframe);
    const res = h.helper.verify();
    assert.equal(res.ok, true);
    assert.equal(res.failures, 0);
    assert.equal(Object.keys(input._inlineStyle).length, 0);
    assert.equal(Object.keys(iframe._inlineStyle).length, 0);
    assert.equal(input.hasAttribute("data-mask"), false);
    assert.equal(input.hasAttribute("data-show"), false);
    assert.equal(res.rects?.length, 2);
  });

  it("B033 zero-DOM capture: prunes detached shadow roots, handles non-flat-tree elements, and fails closed on unreadable geometry", () => {
    const h = createPageHarness();
    const detachedHost = new h.MockHTMLElement("DIV", { isConnected: false });
    const detachedShadow = new h.MockShadowRoot(detachedHost);
    const detachedInput = new h.MockHTMLInputElement("INPUT", { isConnected: false });
    detachedShadow.elements.push(detachedInput);
    h.helper.addRoot(detachedShadow);

    const nonFlatInput = new h.MockHTMLInputElement("INPUT", {
      computed: { display: "" },
      rects: [],
    });
    h.docElements.push(nonFlatInput);

    const okRes = h.helper.verify();
    assert.equal(okRes.ok, true);
    assert.equal(okRes.failures, 0);
    assert.equal(detachedShadow.adoptedStyleSheets.length, 0);

    // Negative security test: non-finite/unreadable geometry on a sensitive field MUST fail closed.
    const brokenInput = new h.MockHTMLInputElement("INPUT", {
      rects: [{ left: Number.NaN, top: 0, right: 100, bottom: 20 }],
    });
    (brokenInput as unknown as { getBoundingClientRect: () => unknown }).getBoundingClientRect = () => ({
      left: Number.NaN,
      top: 0,
      right: 100,
      bottom: 20,
    });
    h.docElements.push(brokenInput);
    const failRes = h.helper.verify();
    assert.equal(failRes.ok, false);
    assert.equal(failRes.failures, 1);
  });

  it("B033 zero-DOM SVG & contenteditable: collects SVG <defs><text> and contenteditable secret text without DOM mutation and masks host PNG", async () => {
    const h = createPageHarness();
    const svgStyle = new h.MockSVGElement("style");
    const svgStyleText = svgStyle.appendChild(new h.MockText(".cls { fill: red; }"));
    const svgDesc = new h.MockSVGElement("desc");
    const svgDescText = svgDesc.appendChild(new h.MockText("Bearer secret-in-desc-1234567890"));
    const svgTitle = new h.MockSVGElement("title");
    const svgTitleText = svgTitle.appendChild(new h.MockText("Icon title"));
    const svgDefs = new h.MockSVGElement("defs");
    const defsNestedText = svgDefs.appendChild(new h.MockSVGElement("text", { rects: [{ left: 5, top: 5, right: 45, bottom: 20 }] }));
    const defsTextNode = defsNestedText.appendChild(new h.MockText("sk-live-defs-use-secret-9999"));
    const editor = new h.MockHTMLElement("DIV", { rects: [{ left: 20, top: 40, right: 180, bottom: 70 }] });
    (editor.setAttribute as (k: string, v: string) => void)("contenteditable", "true");
    const editorText = editor.appendChild(new h.MockText("Draft sk-live-secret-token-1234567890"));

    h.docTextNodes.push(svgStyleText, svgDescText, svgTitleText, defsTextNode, editorText);
    const collected = h.helper.collect(64 * 1024);
    assert.deepEqual(
      Array.from(collected.texts, (t) => t.text),
      ["sk-live-defs-use-secret-9999", "Draft sk-live-secret-token-1234567890"],
    );

    h.helper.apply({ show: [], mask: [0, 1], maskAllText: false });
    const res = h.helper.verify();
    assert.equal(res.ok, true);
    assert.equal(editor.hasAttribute("data-mask"), false, "contenteditable must have zero data-mask attributes");
    assert.equal(editor.hasAttribute("data-show"), false, "contenteditable must have zero data-show attributes");
    assert.equal(Object.keys(editor._inlineStyle).length, 0, "contenteditable must have zero inline style mutations");
    assert.equal(res.rects?.length, 2);

    // Host PNG redaction masks ONLY the secret rect with opaque #808080 while keeping surrounding pixels untouched.
    const { decodePngRgba, encodePngRgba, redactPngBuffer } = await import("./pngRedaction.ts");
    const rgba = new Uint8Array(200 * 100 * 4);
    rgba.fill(255);
    const rawPng = encodePngRgba(200, 100, rgba);
    const redactedPng = redactPngBuffer(rawPng, res.rects ?? [], { cssWidth: 200, cssHeight: 100, marginPx: 0 });
    const decoded = decodePngRgba(redactedPng);
    const insideEditor = (50 * 200 + 80) * 4;
    assert.deepEqual(
      [decoded.rgba[insideEditor], decoded.rgba[insideEditor + 1], decoded.rgba[insideEditor + 2], decoded.rgba[insideEditor + 3]],
      [0x80, 0x80, 0x80, 0xff],
    );
    const outsideEditor = (90 * 200 + 10) * 4;
    assert.deepEqual(
      [decoded.rgba[outsideEditor], decoded.rgba[outsideEditor + 1], decoded.rgba[outsideEditor + 2], decoded.rgba[outsideEditor + 3]],
      [255, 255, 255, 255],
    );

    // Mutating <title>, <style>, SVG <desc> via MutationObserver must NOT mutate attributes or fail verify.
    const htmlTitle = new h.MockHTMLElement("TITLE");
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
  });

  it("B033 live recording mode: attaches closed-ShadowRoot overlay on documentElement with zero body/contenteditable DOM mutations", () => {
    const docElChildren: unknown[] = [];
    let attachedShadowMode: string | undefined;
    const shadowChildren: Array<{ style: Record<string, string>; className?: string; children?: unknown[]; appendChild: (c: unknown) => unknown }> = [];
    const makeEl = (tag: string) => {
      const el: Record<string, unknown> = {
        tagName: tag.toUpperCase(),
        isConnected: true,
        parentNode: null as unknown,
        parentElement: null as unknown,
        childNodes: [] as unknown[],
        style: {} as Record<string, string>,
        attrs: new Map<string, string>(),
        setAttribute(k: string, v: string) { (this["attrs"] as Map<string, string>).set(k, v); },
        getAttribute(k: string) { return (this["attrs"] as Map<string, string>).get(k) ?? null; },
        hasAttribute(k: string) { return (this["attrs"] as Map<string, string>).has(k); },
        removeAttribute(k: string) { (this["attrs"] as Map<string, string>).delete(k); },
        appendChild(child: Record<string, unknown>) {
          child["parentNode"] = this;
          child["parentElement"] = this;
          (this["childNodes"] as unknown[]).push(child);
          if (this === docEl) docElChildren.push(child);
          return child;
        },
        removeChild(child: Record<string, unknown>) {
          child["parentNode"] = null;
          child["isConnected"] = false;
          const idx = docElChildren.indexOf(child);
          if (idx >= 0) docElChildren.splice(idx, 1);
        },
        attachShadow(init: { mode: string }) {
          attachedShadowMode = init.mode;
          return {
            appendChild(child: { style: Record<string, string>; className?: string; appendChild: (c: unknown) => unknown }) {
              shadowChildren.push(child);
              return child;
            },
          };
        },
        getBoundingClientRect() { return { left: 12, top: 24, right: 112, bottom: 48 }; },
      };
      return el;
    };
    class MockElement {}
    class MockHTMLInputElement extends MockElement {}
    class MockText {
      nodeType = 3;
      isConnected = true;
      nodeValue: string;
      parentNode: unknown = null;
      constructor(v: string) { this.nodeValue = v; }
    }
    const docEl = makeEl("html");
    const editor = Object.assign(new MockElement(), makeEl("div"));
    (editor.setAttribute as (k: string, v: string) => void)("contenteditable", "true");
    const secretNode = new MockText("sk-live-recording-canary-987654321");
    secretNode.parentNode = editor;
    const rafCallbacks: Array<() => void> = [];
    class MockDocument {
      documentElement = docEl;
      adoptedStyleSheets: unknown[] = [];
      createElement(tag: string) { return makeEl(tag); }
      querySelectorAll() { return []; }
      createTreeWalker() {
        let done = false;
        return { nextNode: () => (done ? null : ((done = true), secretNode)) };
      }
      addEventListener() {}
      removeEventListener() {}
    }
    const sandbox: Record<string, unknown> = {
      document: new MockDocument(),
      window: { innerWidth: 800, innerHeight: 600, devicePixelRatio: 2, addEventListener() {}, removeEventListener() {} },
      Document: MockDocument,
      ShadowRoot: class {},
      DocumentFragment: class {},
      Element: MockElement,
      HTMLElement: MockElement,
      HTMLInputElement: MockHTMLInputElement,
      HTMLTextAreaElement: class {},
      HTMLSelectElement: class {},
      Node: { TEXT_NODE: 3 },
      NodeFilter: { SHOW_TEXT: 4 },
      TextEncoder,
      requestAnimationFrame: (cb: () => void) => { rafCallbacks.push(cb); return rafCallbacks.length; },
      cancelAnimationFrame: () => {},
      MutationObserver: class { observe() {} disconnect() {} },
      getComputedStyle: () => ({ display: "block", visibility: "visible", opacity: "1", overflowX: "visible", overflowY: "visible", overflow: "visible" }),
    };
    sandbox["globalThis"] = sandbox;
    const installer = NodeVm.runInNewContext(`(${captureRedactionPage.toString()})`, sandbox) as (
      showAttr: string,
      maskAttr: string,
      key: string,
      live: boolean,
    ) => boolean;
    assert.equal(installer("data-show", "data-mask", "liveKey", true), true);
    assert.equal(attachedShadowMode, "closed", "live recording overlay MUST use closed ShadowRoot");
    assert.equal(docElChildren.length, 1, "overlay host attaches to documentElement, never body");
    const helper = sandbox["liveKey"] as {
      collect: (budget: number) => CollectedFrame;
      apply: (decision: { show: number[]; mask: number[]; maskAllText: boolean }) => boolean;
      verify: () => FrameVerification;
      cleanup: () => boolean;
    };
    const collected = helper.collect(64 * 1024);
    assert.equal(collected.texts.length, 1);
    helper.apply({ show: [], mask: [0], maskAllText: false });
    const ver = helper.verify();
    assert.equal(ver.ok, true);
    assert.equal((editor.hasAttribute as (name: string) => boolean)("data-mask"), false);
    assert.equal((editor.hasAttribute as (name: string) => boolean)("data-show"), false);
    assert.equal(Object.keys(editor.style as Record<string, string>).length, 0);
    helper.cleanup();
    assert.equal(docElChildren.length, 0, "cleanup removes overlay host cleanly");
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

it("keeps the owner of a sensitive nested foreign document opaque after verification", async () => {
  const origin = "https://outer.test";
  const cdp = makeFakeCdp({
    frames: [
      { ...TOP_FRAME, origin },
      { frameId: "middle", parentId: "top", ownerBackendNodeId: 71, origin },
      { frameId: "inner", parentId: "middle", sessionId: "S2", ownerBackendNodeId: 72,
        origin: "https://inner.test", fields: [{ type: "password", value: "private" }] },
    ],
    childSessions: [{ sessionId: "S2", targetId: "inner", parentFrameId: "middle" }],
  });
  const capture = await prepare(cdp);
  try {
    assert.ok(cdp.helperCalls.some((c) => c.frameId === "inner" && c.method === "verify"));
    assert.deepEqual(cdp.nodeCalls.filter((c) => c.method === "showOwner").map((c) => c.backendNodeId), [71]);
  } finally { await capture.cleanup(); }
});
