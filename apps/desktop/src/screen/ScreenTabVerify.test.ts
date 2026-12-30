// What the action witness may tell about the focused field, and what counts as in view.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { pageWitnessExpression } from "../preview/automation/AutomationPortShared.ts";
import { collectElementStates } from "../preview/automation/ObservationElementMeta.ts";
import { checkCondition, parseActiveElementProbe } from "./ScreenTabVerify.ts";

describe("the action witness", () => {
  it("omits hashes and selection offsets on password, Korean sensitive and CSS-masked fields", async () => {
    const read = async (over: { readonly type?: string; readonly placeholder?: string; readonly security?: string; readonly label?: string; readonly value: string }) => {
      const activeElement = {
        tagName: "INPUT", type: over.type ?? "text", value: over.value, selectionStart: 1, selectionEnd: 1,
        labels: over.label ? [{ textContent: over.label }] : [], getAttribute: (name: string) => (name === "placeholder" ? (over.placeholder ?? null) : null),
      };
      const sandbox = {
        document: { activeElement, addEventListener: () => undefined },
        MutationObserver: class { observe() {} },
        getComputedStyle: () => ({ getPropertyValue: () => over.security ?? "" }),
      };
      const answer = (await NodeVm.runInNewContext(pageWitnessExpression({ readActiveElement: true }), sandbox)) as { readonly activeElement: Record<string, unknown> };
      return parseActiveElementProbe(answer.activeElement);
    };
    for (const secret of [{ type: "password", value: "hunter2" }, { placeholder: "인증번호 입력", value: "481516" }, { security: "disc", value: "0421" }, { label: "비밀번호", value: "secret99" }])
      assert.deepEqual(await read(secret), { tagName: "INPUT", focusId: 1, filled: true }, JSON.stringify(secret));
    assert.match((await read({ placeholder: "검색어", value: "경복궁" }))?.valueHash ?? "", /^[0-9a-f]{16}$/);
  });
});

describe("an input without any size", () => {
  const viewport = { width: 800, height: 600, scrollX: 0, scrollY: 0 };
  const statesAt = (tag: string, x: number) => collectElementStates({ tag, attrs: {}, ax: undefined, nativeChecked: false, nativeSelected: false, cursor: "", bounds: { x, y: 10, width: 0, height: 0 }, viewport, occluded: false });

  it("stays in the viewport it sits in, and still shows nothing", async () => {
    assert.deepEqual([statesAt("INPUT", 10), statesAt("INPUT", 900), statesAt("DIV", 10)], [[], ["offscreen"], ["offscreen"]]);
    const upload = { frameId: "f", backendNodeId: 5, parentBackendNodeId: null, role: "button", name: "Upload receipt", bounds: { x: 10, y: 10, width: 0, height: 0 }, field: { kind: "file", filled: false } };
    const port = {
      tabStatus: async () => ({ url: "", title: "", navPhase: "loaded" }),
      observe: async () => ({ elements: [upload], frames: [{ frameId: "f" }] }),
    } as unknown as AutomationPort;
    const target = { kind: "ref", elementRef: { backendNodeId: 5 } } as const;
    const met = async (condition: Parameters<typeof checkCondition>[2]) => ((await checkCondition(port, {} as AgentTabRef, condition)) as { readonly met: boolean }).met;
    assert.deepEqual([await met({ target, state: "hidden" }), await met({ target, state: "visible" }), await met({ text: "Upload receipt" })], [true, false, false]);
  });
});
