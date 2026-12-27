import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import {
  ACTIVE_ELEMENT_PROBE_EXPRESSION,
  captureActionSnapshot,
  capturePostActionSnapshot,
  classifyBrowserActionOutcome,
  findElementForTarget,
  parseActiveElementProbe,
  POST_ACTION_SETTLE_MS,
  waitForPostActionSettle,
} from "./ScreenTabVerify.ts";

const REF: AgentTabRef = { threadId: "env:t", tabId: "tab-1", generation: 1 };

describe("BD-213: ScreenTabVerify settle, click focus transition, and activeElement read-back", () => {
  it("bounds post-action settle to 50ms and respects remaining cell deadline", async () => {
    assert.equal(POST_ACTION_SETTLE_MS, 50);
    const sleeps: number[] = [];
    const fakeSleep = async (ms: number) => {
      sleeps.push(ms);
    };

    const waited = await waitForPostActionSettle({ deadline: 10_000, now: () => 1_000, sleep: fakeSleep });
    assert.equal(waited, 50);
    assert.deepEqual(sleeps, [50]);

    // Clamps to remaining budget minus headroom when close to deadline
    const clamped = await waitForPostActionSettle({ deadline: 1_025, now: () => 1_000, sleep: fakeSleep });
    assert.equal(clamped, 20);
    assert.deepEqual(sleeps, [50, 20]);

    // Never sleeps when deadline is already reached or too tight
    const skipped = await waitForPostActionSettle({ deadline: 1_004, now: () => 1_000, sleep: fakeSleep });
    assert.equal(skipped, 0);
    assert.deepEqual(sleeps, [50, 20]);
  });

  it("counts focused transition on target as valid click evidence without confirming already-focused or hover-only focus", () => {
    // Focus moved onto clicked target -> confirmed with observed:focus_changed
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "click",
        { urlHash: "h1", surfaceGeneration: 1, target: { backendNodeId: 7, states: [] } },
        { urlHash: "h1", surfaceGeneration: 1, target: { backendNodeId: 7, states: ["focused"] } },
      ),
      { verdict: "confirmed", evidence: ["observed:focus_changed"] },
    );

    // Already focused before click -> no transition -> unverifiable
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "click",
        { urlHash: "h1", surfaceGeneration: 1, target: { backendNodeId: 7, states: ["focused"] } },
        { urlHash: "h1", surfaceGeneration: 1, target: { backendNodeId: 7, states: ["focused"] } },
      ),
      { verdict: "unverifiable", evidence: [] },
    );

    // Non-click op (hover) with focus change alone stays unverifiable
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "hover",
        { urlHash: "h1", surfaceGeneration: 1, target: { backendNodeId: 7, states: [] } },
        { urlHash: "h1", surfaceGeneration: 1, target: { backendNodeId: 7, states: ["focused"] } },
      ),
      { verdict: "unverifiable", evidence: [] },
    );
  });

  it("probes document.activeElement when targetBackendNodeId is undefined and confirms focused type_text/press_key changes", async () => {
    const probeOpts: Array<Record<string, unknown>> = [];
    const sleeps: number[] = [];
    let call = 0;
    const port = {
      actionProbe: async (_ref: AgentTabRef, opts?: Record<string, unknown>) => {
        probeOpts.push(opts ?? {});
        call += 1;
        return {
          urlHash: "u1",
          surfaceGeneration: 1,
          navPhase: "loaded",
          activeElement:
            call === 1
              ? { tagName: "INPUT", filled: false, valueHash: "v0", selectionStart: 0, selectionEnd: 0 }
              : { tagName: "INPUT", filled: true, valueHash: "v1", selectionStart: 5, selectionEnd: 5 },
        };
      },
    } as unknown as AutomationPort;

    const before = await captureActionSnapshot(port, REF, { deadline: 10_000, now: () => 0 });
    const after = await capturePostActionSnapshot(port, REF, {
      deadline: 10_000,
      now: () => 0,
      sleep: async (ms) => {
        sleeps.push(ms);
      },
    });

    assert.equal(probeOpts[0]?.["readActiveElement"], true);
    assert.deepEqual(sleeps, [50]);
    assert.deepEqual(classifyBrowserActionOutcome("type_text", before, after), {
      verdict: "confirmed",
      evidence: ["observed:value_changed"],
    });

    // Press Tab moving focus to another activeElement confirms observed:focus_changed
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "press_key",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 10 } },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "BUTTON", backendNodeId: 11 } },
      ),
      { verdict: "confirmed", evidence: ["observed:focus_changed"] },
    );
  });

  it("provides a safe non-leaking ACTIVE_ELEMENT_PROBE_EXPRESSION and parses activeElement snapshots", () => {
    assert.ok(ACTIVE_ELEMENT_PROBE_EXPRESSION.includes("document.activeElement"));
    assert.deepEqual(
      parseActiveElementProbe({
        tagName: "INPUT",
        filled: true,
        valueHash: "deadbeef",
        selectionStart: 4,
        selectionEnd: 4,
      }),
      {
        tagName: "INPUT",
        filled: true,
        valueHash: "deadbeef",
        selectionStart: 4,
        selectionEnd: 4,
      },
    );
    assert.equal(parseActiveElementProbe(null), null);
  });

  it("R2 P0: ACTIVE_ELEMENT_PROBE_EXPRESSION omits valueHash, textHash, and selection offsets on password, Korean sensitive, and CSS-masked fields", () => {
    const runProbe = (
      elInit: {
        readonly tagName: string;
        readonly type?: string;
        readonly attrs?: Record<string, string>;
        readonly value?: string;
        readonly selectionStart?: number;
        readonly selectionEnd?: number;
        readonly style?: Record<string, string>;
        readonly labels?: ReadonlyArray<{ readonly textContent: string }>;
        readonly closestLabel?: { readonly textContent: string } | null;
      },
      byId: Record<string, { readonly textContent: string }> = {},
      selectors: Record<string, { readonly textContent: string }> = {},
    ) => {
      const attrs = elInit.attrs ?? {};
      const styleMap = elInit.style ?? {};
      const activeElement = {
        tagName: elInit.tagName.toUpperCase(),
        type: elInit.type ?? attrs["type"] ?? "text",
        name: attrs["name"] ?? "",
        id: attrs["id"] ?? "",
        value: elInit.value ?? "",
        textContent: elInit.value ?? "",
        selectionStart: elInit.selectionStart ?? (elInit.value ?? "").length,
        selectionEnd: elInit.selectionEnd ?? (elInit.value ?? "").length,
        isContentEditable: false,
        labels: elInit.labels ?? [],
        getAttribute: (k: string) => (k in attrs ? attrs[k]! : null),
        closest: (sel: string) => (sel === "label" ? (elInit.closestLabel ?? null) : null),
      };
      const sandbox = {
        document: {
          body: {},
          documentElement: {},
          activeElement,
          getElementById: (id: string) => byId[id] ?? null,
          querySelector: (sel: string) => selectors[sel] ?? null,
        },
        window: {
          getComputedStyle: () => ({
            webkitTextSecurity: styleMap["-webkit-text-security"] ?? styleMap["webkitTextSecurity"] ?? "",
            getPropertyValue: (prop: string) => styleMap[prop] ?? "",
          }),
        },
        CSS: { escape: (s: string) => s.replace(/["\\]/g, "\\$&") },
      };
      return NodeVm.runInNewContext(ACTIVE_ELEMENT_PROBE_EXPRESSION, sandbox) as Record<string, unknown> | null;
    };

    const sensitiveCases = [
      runProbe({ tagName: "input", type: "password", value: "hunter2" }),
      runProbe({ tagName: "input", type: "text", attrs: { placeholder: "인증번호 입력" }, value: "481516" }),
      runProbe({ tagName: "input", type: "text", attrs: { id: "pin" }, style: { "-webkit-text-security": "disc" }, value: "0421" }),
      runProbe(
        { tagName: "input", type: "text", attrs: { id: "pw-field", "aria-label": "입력창" }, value: "secret99" },
        {},
        { 'label[for="pw-field"]': { textContent: "비밀번호" } },
      ),
    ];

    for (const probed of sensitiveCases) {
      assert.deepEqual(parseActiveElementProbe(probed), { tagName: "INPUT", filled: true });
      assert.equal(probed?.["valueHash"], undefined);
      assert.equal(probed?.["textHash"], undefined);
      assert.equal(probed?.["selectionStart"], undefined);
      assert.equal(probed?.["selectionEnd"], undefined);
    }

    // Ordinary non-sensitive search field still provides hash & selection offsets (without raw value)
    const normal = runProbe({ tagName: "input", type: "text", attrs: { placeholder: "검색어" }, value: "경복궁" });
    assert.equal(normal?.["tagName"], "INPUT");
    assert.equal(normal?.["filled"], true);
    assert.equal(typeof normal?.["valueHash"], "string");
    assert.ok(!String(normal?.["valueHash"]).includes("경복궁"));
    assert.equal(normal?.["selectionStart"], 3);
    assert.equal(normal?.["selectionEnd"], 3);
  });

  it("R2 P1: type_text never confirms on blur/focus-loss no-op and click requires gaining/moving focus onto a non-null element", () => {
    // type_text losing focus (INPUT -> null) with zero value/dom/state change MUST stay unverifiable
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "type_text",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", filled: false, valueHash: "v0" } },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: null },
      ),
      { verdict: "unverifiable", evidence: [] },
    );

    // type_text focus drift (INPUT -> BUTTON) without value/dom/state change MUST stay unverifiable
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "type_text",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 1 } },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "BUTTON", backendNodeId: 2 } },
      ),
      { verdict: "unverifiable", evidence: [] },
    );

    // click blurring to null (INPUT -> null) MUST stay unverifiable
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "click",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 1 } },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: null },
      ),
      { verdict: "unverifiable", evidence: [] },
    );

    // click gaining focus onto a non-null element (null -> INPUT) confirms observed:focus_changed
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "click",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: null },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 1 } },
      ),
      { verdict: "confirmed", evidence: ["observed:focus_changed"] },
    );
  });

  it("BT-K08: type_text never returns confirmed from unrelated DOM/focus/selection churn without valueHash or filled evidence", () => {
    // 1. Focus moved from BUTTON (filled: undefined) to empty INPUT (filled: false) -> MUST be unverifiable!
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "type_text",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "BUTTON", backendNodeId: 1 } },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 2, filled: false, valueHash: "empty" } },
      ),
      { verdict: "unverifiable", evidence: [] },
    );

    // 2. Caret moved inside already-filled INPUT while valueHash and filled stayed identical -> MUST be unverifiable!
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "type_text",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 2, filled: true, valueHash: "same", selectionStart: 0, selectionEnd: 0 } },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 2, filled: true, valueHash: "same", selectionStart: 5, selectionEnd: 5 } },
      ),
      { verdict: "unverifiable", evidence: [] },
    );

    // 3. Unrelated target DOM/state churn (textHash, states, target null->non-null, activeElement textHash) -> MUST be unverifiable!
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "type_text",
        { urlHash: "u1", surfaceGeneration: 1, target: { backendNodeId: 7, states: [], textHash: "t1", filled: false, valueHash: "v0" } },
        { urlHash: "u1", surfaceGeneration: 1, target: { backendNodeId: 7, states: ["expanded"], textHash: "t2", filled: false, valueHash: "v0" } },
      ),
      { verdict: "unverifiable", evidence: [] },
    );
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "type_text",
        { urlHash: "u1", surfaceGeneration: 1, target: null, activeElement: { tagName: "DIV", textHash: "a" } },
        { urlHash: "u1", surfaceGeneration: 1, target: { backendNodeId: 7, filled: false }, activeElement: { tagName: "DIV", textHash: "b" } },
      ),
      { verdict: "unverifiable", evidence: [] },
    );

    // 4. Legitimate sensitive field transition (filled: false -> true, no valueHash) STILL confirms!
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "type_text",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 3, filled: false } },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "INPUT", backendNodeId: 3, filled: true } },
      ),
      { verdict: "confirmed", evidence: ["observed:value_changed"] },
    );

    // 5. Legitimate valueHash change on already-filled input/contenteditable STILL confirms!
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "type_text",
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "DIV", backendNodeId: 4, filled: true, valueHash: "h0", textHash: "h0" } },
        { urlHash: "u1", surfaceGeneration: 1, activeElement: { tagName: "DIV", backendNodeId: 4, filled: true, valueHash: "h1", textHash: "h1" } },
      ),
      { verdict: "confirmed", evidence: ["observed:value_changed"] },
    );
  });

  it("B012: classifyBrowserActionOutcome confirms innerScrollX/innerScrollY changes when window scrollY is 0", () => {
    assert.deepEqual(
      classifyBrowserActionOutcome(
        "scroll",
        { urlHash: "u1", surfaceGeneration: 1, scrollX: 0, scrollY: 0, innerScrollX: 0, innerScrollY: 0 },
        { urlHash: "u1", surfaceGeneration: 1, scrollX: 0, scrollY: 0, innerScrollX: 0, innerScrollY: 320 },
      ),
      { verdict: "confirmed", evidence: ["observed:scroll_changed"] },
    );
  });

  it("finds the element at a viewport point of a scrolled page, whose observed boxes are the document's", () => {
    const element = (backendNodeId: number, y: number) => ({ frameId: "top", backendNodeId, parentBackendNodeId: null, role: "button", bounds: { x: 0, y, width: 100, height: 40 } });
    const page = { elements: [element(1, 0), element(2, 1200)], frames: [], title: "", url: "https://app.example/" };
    const at = (scroll?: { readonly x: number; readonly y: number }) =>
      findElementForTarget({} as AutomationPort, REF, { ...page, ...(scroll ? { scroll } : {}) } as unknown as Parameters<typeof findElementForTarget>[2], { kind: "point", point: { x: 20, y: 20 } }, null)?.backendNodeId;
    assert.equal(at({ x: 0, y: 1200 }), 2);
    assert.equal(at({ x: 0, y: 0 }), 1);
    assert.equal(at({ x: 500, y: 0 }), undefined, "scrolled sideways past both");
    assert.equal(at(), 1, "an observation that does not tell its scroll is taken as unscrolled");
  });

  it("B097: finalizeDialogGuardedInputOutcome waits POST_ACTION_SETTLE_MS before reading the post-action snapshot", async () => {
    const { finalizeDialogGuardedInputOutcome } = await import("./ScreenTabVerify.ts");
    const sleeps: number[] = [];
    let settled = false;
    const port = {
      actionProbe: async () => ({
        urlHash: "u1",
        surfaceGeneration: 1,
        navPhase: "loaded",
        target: { exists: true, checked: settled },
      }),
    } as unknown as AutomationPort;

    const result = await finalizeDialogGuardedInputOutcome({
      port,
      tabRef: REF,
      op: "click",
      outcome: { kind: "ok", receipt: { kind: "dispatched", requestId: "req-b097" } },
      hadDialogBefore: false,
      before: { urlHash: "u1", surfaceGeneration: 1, target: { backendNodeId: 7, checked: false } },
      verifyOpts: {
        targetBackendNodeId: 7,
        deadline: 10_000,
        now: () => 0,
        sleep: async (ms) => {
          sleeps.push(ms);
          settled = true;
        },
      },
    });
    assert.deepEqual(sleeps, [POST_ACTION_SETTLE_MS]);
    assert.equal(result.kind, "ok");
    assert.deepEqual((result.value as { _verification?: unknown })?._verification, {
      verdict: "confirmed",
      evidence: ["observed:state_changed"],
    });
  });
});
