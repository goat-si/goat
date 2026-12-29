// Security guard: ACTIVE_ELEMENT_PROBE_EXPRESSION omits hashes and selection offsets on sensitive fields.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import { ACTIVE_ELEMENT_PROBE_EXPRESSION, parseActiveElementProbe } from "./ScreenTabVerify.ts";

describe("ScreenTabVerify sensitive field redaction", () => {
  it("R2 P0: ACTIVE_ELEMENT_PROBE_EXPRESSION omits valueHash, textHash, and selection offsets on password, Korean sensitive, and CSS-masked fields", () => {
    const runProbe = (
      elInit: {
        readonly tagName: string;
        readonly type?: string;
        readonly attrs?: Record<string, string>;
        readonly value?: string;
        readonly style?: Record<string, string>;
      },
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
        selectionStart: (elInit.value ?? "").length,
        selectionEnd: (elInit.value ?? "").length,
        isContentEditable: false,
        labels: [],
        getAttribute: (k: string) => (k in attrs ? attrs[k]! : null),
        closest: () => null,
      };
      const sandbox = {
        document: {
          body: {},
          documentElement: {},
          activeElement,
          getElementById: () => null,
          querySelector: (sel: string) => selectors[sel] ?? null,
        },
        window: {
          getComputedStyle: () => ({
            webkitTextSecurity: styleMap["-webkit-text-security"] ?? "",
            getPropertyValue: (prop: string) => styleMap[prop] ?? "",
          }),
        },
        CSS: { escape: (s: string) => s.replace(/["\\]/g, "\\$&") },
      };
      return NodeVm.runInNewContext(ACTIVE_ELEMENT_PROBE_EXPRESSION, sandbox) as Record<string, unknown> | null;
    };

    for (const probed of [
      runProbe({ tagName: "input", type: "password", value: "hunter2" }),
      runProbe({ tagName: "input", type: "text", attrs: { placeholder: "인증번호 입력" }, value: "481516" }),
      runProbe({ tagName: "input", type: "text", attrs: { id: "pin" }, style: { "-webkit-text-security": "disc" }, value: "0421" }),
      runProbe(
        { tagName: "input", type: "text", attrs: { id: "pw-field", "aria-label": "입력창" }, value: "secret99" },
        { 'label[for="pw-field"]': { textContent: "비밀번호" } },
      ),
    ]) {
      assert.deepEqual(parseActiveElementProbe(probed), { tagName: "INPUT", filled: true });
      assert.equal(probed?.["valueHash"], undefined);
      assert.equal(probed?.["textHash"], undefined);
      assert.equal(probed?.["selectionStart"], undefined);
      assert.equal(probed?.["selectionEnd"], undefined);
    }

    const normal = runProbe({ tagName: "input", type: "text", attrs: { placeholder: "검색어" }, value: "경복궁" });
    assert.equal(typeof normal?.["valueHash"], "string");
    assert.ok(!String(normal?.["valueHash"]).includes("경복궁"));
  });
});
