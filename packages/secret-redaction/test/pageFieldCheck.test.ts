import { describe, expect, it } from "vitest";
import { isSensitiveField, SENSITIVE_FIELD_PAGE_SOURCE } from "../src/index.ts";

interface FakeField {
  readonly tagName: string;
  readonly attrs?: Record<string, string>;
  readonly labels?: ReadonlyArray<string>;
  readonly security?: string;
  readonly children?: ReadonlyArray<FakeField>;
}

function element(field: FakeField): Record<string, unknown> {
  const attrs = field.attrs ?? {};
  const view = { getComputedStyle: (el: { security: string }) => ({ getPropertyValue: () => el.security }) };
  return {
    nodeType: 1,
    tagName: field.tagName,
    type: attrs["type"],
    security: field.security ?? "none",
    isContentEditable: attrs["contenteditable"] === "true",
    labels: (field.labels ?? []).map((textContent) => ({ textContent })),
    ownerDocument: { defaultView: view },
    getAttribute: (name: string) => attrs[name] ?? null,
    querySelectorAll: () => (field.children ?? []).map(element),
  };
}

const run = (name: string, field: FakeField): unknown =>
  new Function("el", `${SENSITIVE_FIELD_PAGE_SOURCE}\nreturn ${name}(el);`)(element(field));
const sensitive = (field: FakeField) => run("goatSensitiveField", field);
const input = (attrs: Record<string, string>): FakeField => ({ tagName: "INPUT", attrs });

describe("the sensitive-field check that runs in pages", () => {
  it("knows the Korean credential labels on every hint attribute and on labels", () => {
    for (const hint of ["비밀번호", "인증번호", "보안문자", "주민등록번호", "카드번호", "유효기간", "보안카드", "간편비밀번호", "결제비밀번호", "계좌번호", "패스코드"]) {
      for (const attribute of ["name", "id", "aria-label", "placeholder", "title"]) {
        expect(sensitive(input({ type: "text", [attribute]: hint })), `${attribute}=${hint}`).toBe(true);
      }
      expect(sensitive({ tagName: "INPUT", labels: [hint] }), `label=${hint}`).toBe(true);
      for (const type of ["checkbox", "radio"]) expect(sensitive(input({ type, name: hint })), `${type}`).toBe(false);
    }
  });

  it("agrees with isSensitiveField wherever that finds a secret", () => {
    const fields = [
      { type: "password" }, { type: "text", autocomplete: "one-time-code" }, { type: "text", autocomplete: "section-a cc-exp" },
      { type: "text", name: "sessionKey" }, { type: "text", id: "csrf" }, { type: "text", placeholder: "暗証番号" }, { type: "text", name: "apiKey" }, { type: "text", name: "oneTimeCode" }, { type: "text", id: "one_time_code" },
    ];
    for (const field of fields) {
      expect(isSensitiveField(field), JSON.stringify(field)).toBe(true);
      expect(sensitive(input(field)), JSON.stringify(field)).toBe(true);
    }
  });

  it("keeps the words the earlier page checks refused, and ordinary fields stay readable", () => {
    for (const name of ["pin", "user_pin", "userPin", "newPIN", "user_ssn", "cardNumber", "cc-name", "csc", "pass1", "pass1-text", "userpass", "dbpass", "passkey", "userssn", "ssn1", "passportNo"]) {
      expect(sensitive(input({ type: "text", name, ...(name === "cc-name" ? { autocomplete: name } : {}) })), name).toBe(true);
    }
    for (const name of ["shipping", "opinion", "spinner", "passenger", "classname", "businessnumber", "company", "city", "검색어", "이름"]) {
      expect(sensitive(input({ type: "text", name })), name).toBe(false);
    }
  });

  it("treats text drawn as dots as sensitive, on any element", () => {
    expect(sensitive({ tagName: "DIV", attrs: { contenteditable: "true" }, security: "disc" })).toBe(true);
    expect(sensitive({ tagName: "SPAN", security: "circle" })).toBe(true);
    expect(sensitive({ tagName: "SPAN", security: "none" })).toBe(false);
  });

  it("finds a sensitive descendant, and gives up on trees too large to inspect", () => {
    const holds = (children: ReadonlyArray<FakeField>) => run("goatHoldsSensitiveField", { tagName: "DIV", children });
    expect(holds([{ tagName: "SPAN" }, input({ type: "text", "aria-label": "카드번호" })])).toBe(true);
    expect(holds([{ tagName: "SPAN", security: "disc" }])).toBe(true);
    expect(holds([{ tagName: "SPAN" }, input({ type: "checkbox", name: "token" })])).toBe(false);
    expect(holds(Array.from({ length: 5_001 }, () => ({ tagName: "SPAN" })))).toBe(true);
  });
});
