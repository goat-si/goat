// observe() draft builder (ObservationDraftBuilder.ts) on synthetic DOMSnapshot / AX / frame-tree fixtures, with
// P3-V's real isSensitiveField and the finalize + delivery steps after it.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { isSensitiveField, redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import { createDeliverySessions } from "./DeliverySession.ts";
import { finalizeObservation, observationSlots, type ObservationMasking } from "./Observation.ts";
import { buildObservationDraft, type AxNode, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";

type Spec = {
  type: 1 | 3 | 9 | 11;
  name?: string;
  parent: number;
  attrs?: Record<string, string>;
  text?: string;
  value?: string;
  textValue?: string;
  checked?: boolean;
  selected?: boolean;
  shadow?: "open" | "closed";
  contentDoc?: number;
  laidOut?: boolean;
  style?: { visibility?: string; security?: string; modify?: string };
};

/** Chromium's snapshot shape from readable node specs (one spec list per document). */
function snapshot(documents: Array<{ url: string; frameId: string; nodes: Spec[] }>, backendBase = 1): DomSnapshot {
  const strings: string[] = [];
  const index = new Map<string, number>();
  const s = (value: string) => {
    const at = index.get(value);
    if (at !== undefined) return at;
    strings.push(value);
    index.set(value, strings.length - 1);
    return strings.length - 1;
  };
  let backend = backendBase;
  return {
    strings,
    documents: documents.map((doc) => {
      const layout = { nodeIndex: [] as number[], styles: [] as number[][], bounds: [] as number[][], text: [] as number[] };
      const inputValue = { index: [] as number[], value: [] as number[] };
      const textValue = { index: [] as number[], value: [] as number[] };
      const contentDocumentIndex = { index: [] as number[], value: [] as number[] };
      const shadowRootType = { index: [] as number[], value: [] as number[] };
      const inputChecked = { index: [] as number[] };
      const optionSelected = { index: [] as number[] };
      doc.nodes.forEach((node, at) => {
        if (node.value !== undefined) (inputValue.index.push(at), inputValue.value.push(s(node.value)));
        if (node.textValue !== undefined) (textValue.index.push(at), textValue.value.push(s(node.textValue)));
        if (node.contentDoc !== undefined) (contentDocumentIndex.index.push(at), contentDocumentIndex.value.push(node.contentDoc));
        if (node.shadow) (shadowRootType.index.push(at), shadowRootType.value.push(s(node.shadow)));
        if (node.checked) inputChecked.index.push(at);
        if (node.selected) optionSelected.index.push(at);
        if (node.laidOut !== false && (node.type === 1 || node.type === 3)) {
          layout.nodeIndex.push(at);
          layout.styles.push([s(node.style?.visibility ?? "visible"), s(node.style?.security ?? "none"), s(node.style?.modify ?? "read-only")]);
          layout.bounds.push([0, at * 10, 100, 10]);
          layout.text.push(node.type === 3 ? s(node.text ?? "") : -1);
        }
      });
      return {
        documentURL: s(doc.url),
        frameId: s(doc.frameId),
        nodes: {
          parentIndex: doc.nodes.map((node) => node.parent),
          nodeType: doc.nodes.map((node) => node.type),
          nodeName: doc.nodes.map((node) => s(node.name ?? (node.type === 3 ? "#text" : node.type === 9 ? "#document" : "#document-fragment"))),
          backendNodeId: doc.nodes.map(() => backend++),
          attributes: doc.nodes.map((node) => Object.entries(node.attrs ?? {}).flatMap(([key, value]) => [s(key), s(value)])),
          inputValue,
          textValue,
          inputChecked,
          optionSelected,
          contentDocumentIndex,
          shadowRootType,
        },
        layout,
      };
    }),
  };
}

const ref = { threadId: "env:t", tabId: "tab", generation: 1 };
const tree = (children: FrameTreeNode[] = []): FrameTreeNode => ({ frame: { id: "F0", url: "https://shop.example/" }, childFrames: children });
const build = (snap: DomSnapshot, ax: AxNode[] = [], frameTree = tree()) =>
  buildObservationDraft({ ref, surfaceGeneration: 1, title: "Shop", snapshot: snap, ax, frameTree, isSensitiveField });

// A checkout page: heading, link, email, password, card number, OTP, a contenteditable note, a select, a hidden span.
const page = () =>
  snapshot([
    {
      url: "https://shop.example/checkout",
      frameId: "F0",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "HTML", parent: 0 },
        { type: 1, name: "BODY", parent: 1 },
        { type: 1, name: "H1", parent: 2 },
        { type: 3, parent: 3, text: "Checkout" },
        { type: 1, name: "A", parent: 2, attrs: { href: "/terms" } },
        { type: 3, parent: 5, text: "Terms" },
        { type: 1, name: "INPUT", parent: 2, attrs: { type: "email", name: "email" }, value: "me@example.com" },
        { type: 1, name: "INPUT", parent: 2, attrs: { type: "password", name: "pw" }, value: "hunter2xyz" },
        { type: 1, name: "INPUT", parent: 2, attrs: { autocomplete: "cc-number", name: "card" }, value: "4111111111111111" },
        { type: 1, name: "INPUT", parent: 2, attrs: { autocomplete: "one-time-code" }, value: "481516" },
        { type: 1, name: "DIV", parent: 2, attrs: { contenteditable: "true" } },
        { type: 3, parent: 11, text: "my private note" },
        { type: 1, name: "SELECT", parent: 2, attrs: { name: "country" } },
        { type: 1, name: "OPTION", parent: 13 },
        { type: 3, parent: 14, text: "France" },
        { type: 1, name: "OPTION", parent: 13, selected: true },
        { type: 3, parent: 16, text: "Korea" },
        { type: 1, name: "SPAN", parent: 2, style: { visibility: "hidden" } },
        { type: 3, parent: 18, text: "hidden words" },
        { type: 1, name: "SPAN", parent: 2 },
        { type: 3, parent: 20, text: "not rendered", laidOut: false },
        { type: 1, name: "SCRIPT", parent: 2 },
        { type: 3, parent: 22, text: "var token = 1" },
      ],
    },
  ]);

test("document order, roles and names from the AX tree, links, fields with kind and filled only", () => {
  const snap = page();
  const ax: AxNode[] = [
    { backendDOMNodeId: 4, role: { value: "heading" }, name: { value: "Checkout" } },
    { backendDOMNodeId: 6, role: { value: "link" }, name: { value: "Terms" } },
    { backendDOMNodeId: 8, role: { value: "textbox" }, name: { value: "Email" } },
    { backendDOMNodeId: 14, role: { value: "combobox" }, name: { value: "Country" } },
  ];
  const { draft } = build(snap, ax);
  const summary = draft.elements.map((each) => [each.role, each.name ?? each.text ?? "", each.field?.kind ?? "", each.sensitive ? "S" : ""]);
  // The text runs that only repeat those names are left out.
  assert.deepEqual(summary.slice(0, 3), [
    ["heading", "Checkout", "", ""],
    ["link", "Terms", "", ""],
    ["textbox", "Email", "email", ""],
  ]);
  assert.equal(draft.elements.find((each) => each.role === "link")?.href, "/terms");
  assert.equal(draft.elements.find((each) => each.role === "heading")?.level, 1);
  const email = draft.elements.find((each) => each.name === "Email");
  assert.deepEqual(email?.field, { kind: "email", filled: true });
  assert.deepEqual(draft.elements.find((each) => each.name === "Country")?.field, { kind: "select", filled: true, selected: ["Korea"] });
  // Hidden, unrendered and script text never become runs; field text never does either.
  const runs = draft.elements.filter((each) => each.role === "text").map((each) => each.text);
  assert.deepEqual(runs, []);
  // Without names from the accessibility tree the same runs are the only place that text is.
  assert.deepEqual(build(snap).draft.elements.filter((each) => each.role === "text").map((each) => each.text), ["Checkout", "Terms"]);
});

test("password, card and OTP fields are sensitive and their values go only to sensitiveValues; contenteditable text is never a run", () => {
  const { draft, sensitiveValues } = build(page());
  const sensitive = draft.elements.filter((each) => each.sensitive).map((each) => each.field?.kind);
  assert.deepEqual(sensitive, ["password", "text", "text"]);
  assert.deepEqual([...sensitiveValues].sort(), ["4111111111111111", "481516", "hunter2xyz"]);
  const json = JSON.stringify(draft);
  for (const secret of ["hunter2xyz", "4111111111111111", "481516", "my private note", "me@example.com"]) assert.ok(!json.includes(secret), secret);
  assert.deepEqual(draft.elements.find((each) => each.field?.kind === "contenteditable")?.field, { kind: "contenteditable", filled: true });
});

test("CSS text-security masks a field as sensitive", () => {
  const snap = snapshot([
    { url: "https://a.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "INPUT", parent: 0, attrs: { name: "pin-ish" }, value: "7788", style: { security: "disc" } },
    ] },
  ]);
  const { draft, sensitiveValues } = build(snap, [], { frame: { id: "F0", url: "https://a.example/" } });
  assert.equal(draft.elements[0]?.sensitive, true);
  assert.deepEqual(sensitiveValues, ["7788"]);
});

test("iframes: same-origin and safe same-process cross-origin content are walked in place; sensitive and out-of-process frames are omitted (BD-201)", () => {
  const snap = snapshot([
    { url: "https://shop.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "BODY", parent: 0 },
      { type: 3, parent: 1, text: "before" },
      { type: 1, name: "IFRAME", parent: 1, contentDoc: 1 },
      { type: 1, name: "IFRAME", parent: 1, contentDoc: 2 },
      { type: 1, name: "IFRAME", parent: 1, contentDoc: 3 },
      { type: 3, parent: 1, text: "after" },
    ] },
    { url: "https://shop.example/inner", frameId: "F1", nodes: [{ type: 9, parent: -1 }, { type: 3, parent: 0, text: "inner same-origin" }] },
    { url: "https://widgets.example/card", frameId: "F2", nodes: [{ type: 9, parent: -1 }, { type: 3, parent: 0, text: "safe cross-origin widget" }] },
    { url: "https://pay.example/card", frameId: "F4", nodes: [{ type: 9, parent: -1 }, { type: 3, parent: 0, text: "payment secret text" }] },
  ]);
  const frameTree = tree([
    { frame: { id: "F1", parentId: "F0", url: "https://shop.example/inner" } },
    { frame: { id: "F2", parentId: "F0", url: "https://widgets.example/card" } },
    { frame: { id: "F4", parentId: "F0", url: "https://pay.example/card" } },
    { frame: { id: "F3", parentId: "F0", url: "https://checkout.example/" } },
  ]);
  const { draft } = build(snap, [], frameTree);
  assert.deepEqual(draft.elements.filter((each) => each.role === "text").map((each) => each.text), ["before", "inner same-origin", "safe cross-origin widget", "after"]);
  assert.deepEqual(draft.frames.map((frame) => [frame.frameId, frame.omitted ?? "ok"]), [["F0", "ok"], ["F1", "ok"], ["F2", "ok"], ["F4", "cross_origin"], ["F3", "cross_origin"]]);
  assert.ok(!JSON.stringify(draft).includes("payment secret text"));
});

test("shadow DOM in Chromium's flat-tree shape: non-sensitive origin pierces closed shadow with field masking; sensitive origin keeps closed_shadow omission", () => {
  const safeSnap = snapshot([
    { url: "https://a.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "DIV", parent: 0 },
      { type: 3, parent: 1, text: "open shadow text", shadow: "open" },
      { type: 1, name: "DIV", parent: 0 },
      { type: 1, name: "BUTTON", parent: 3, shadow: "closed" },
      { type: 3, parent: 4, text: "closed shadow action", shadow: "closed" },
      { type: 1, name: "INPUT", parent: 3, attrs: { type: "password" }, value: "ClosedPass99", shadow: "closed" },
    ] },
  ]);
  const safeBuilt = build(safeSnap, [{ backendDOMNodeId: 5, role: { value: "button" }, name: { value: "closed shadow action" } }], { frame: { id: "F0", url: "https://a.example/" } });
  assert.ok(safeBuilt.draft.elements.some((each) => each.text === "open shadow text"));
  assert.ok(safeBuilt.draft.elements.some((each) => each.role === "button" && each.name === "closed shadow action"));
  assert.ok(safeBuilt.draft.elements.some((each) => each.sensitive === true && each.field?.kind === "password"));
  assert.ok(safeBuilt.sensitiveValues.includes("ClosedPass99"));
  assert.ok(!JSON.stringify(safeBuilt.draft).includes("ClosedPass99"));

  const sensitiveSnap = snapshot([
    { url: "https://pay.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "DIV", parent: 0 },
      { type: 3, parent: 1, text: "open shadow text", shadow: "open" },
      { type: 1, name: "DIV", parent: 0 },
      { type: 1, name: "SPAN", parent: 3, shadow: "closed" },
      { type: 3, parent: 4, text: "closed shadow secret", shadow: "closed" },
      { type: 3, parent: 3, text: "second closed sibling", shadow: "closed" },
    ] },
  ]);
  const { draft } = build(sensitiveSnap, [], { frame: { id: "F0", url: "https://pay.example/" } });
  assert.deepEqual(draft.elements.map((each) => each.text ?? each.omitted), ["open shadow text", "closed_shadow"]);
  assert.ok(!JSON.stringify(draft).includes("closed shadow"));
});

test("names never carry typed text or fenced closed-shadow text (review P1-2 on 1058fc1)", () => {
  const snap = snapshot([
    { url: "https://pay.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "H1", parent: 0, attrs: { contenteditable: "true" } },
      { type: 3, parent: 1, text: "my typed draft" },
      { type: 1, name: "A", parent: 0, attrs: { href: "/x" } },
      { type: 1, name: "SPAN", parent: 3, attrs: { contenteditable: "true" } },
      { type: 3, parent: 4, text: "typed in a link" },
      { type: 1, name: "TD", parent: 0 },
      { type: 1, name: "INPUT", parent: 6, attrs: { type: "text" }, value: "cell value typed" },
      { type: 1, name: "A", parent: 0, attrs: { href: "/y", "aria-label": "Account" } },
      { type: 1, name: "SPAN", parent: 8, shadow: "closed" },
      { type: 3, parent: 9, text: "closed host text", shadow: "closed" },
      { type: 1, name: "BUTTON", parent: 0 },
      { type: 3, parent: 11, text: "Pay" },
    ] },
  ]);
  const ax: AxNode[] = [
    { backendDOMNodeId: 2, role: { value: "heading" }, name: { value: "my typed draft" } },
    { backendDOMNodeId: 4, role: { value: "link" }, name: { value: "typed in a link" } },
    { backendDOMNodeId: 7, role: { value: "cell" }, name: { value: "cell value typed" } },
    { backendDOMNodeId: 8, role: { value: "textbox" }, name: { value: "Note" } },
    { backendDOMNodeId: 9, role: { value: "link" }, name: { value: "closed host text" } },
    { backendDOMNodeId: 12, role: { value: "button" }, name: { value: "Pay" } },
  ];
  const { draft } = build(snap, ax, { frame: { id: "F0", url: "https://pay.example/" } });
  const json = JSON.stringify(draft);
  for (const leak of ["my typed draft", "typed in a link", "cell value typed", "closed host text"]) assert.ok(!json.includes(leak), leak);
  assert.equal(draft.elements.find((each) => each.href === "/y")?.name, "Account");
  assert.equal(draft.elements.find((each) => each.role === "button")?.name, "Pay");
  assert.equal(draft.elements.find((each) => each.role === "textbox")?.name, "Note");
});

test("textarea values come from textValue: filled, and remembered when sensitive (review P1-3 on 1058fc1)", () => {
  const snap = snapshot([
    { url: "https://a.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "TEXTAREA", parent: 0, attrs: { name: "notes" }, textValue: "plain notes" },
      { type: 1, name: "TEXTAREA", parent: 0, attrs: { name: "password" }, textValue: "secret paragraph" },
      { type: 1, name: "DIV", parent: 0, attrs: { contenteditable: "true" }, style: { security: "disc" } },
      { type: 3, parent: 3, text: "masked editable text" },
      { type: 1, name: "SELECT", parent: 0, attrs: { autocomplete: "cc-exp-year" } },
      { type: 1, name: "OPTION", parent: 5, selected: true },
      { type: 3, parent: 6, text: "2031" },
    ] },
  ]);
  const { draft, sensitiveValues } = build(snap, [], { frame: { id: "F0", url: "https://a.example/" } });
  const fields = draft.elements.filter((each) => each.field);
  assert.deepEqual(fields.map((each) => [each.field?.kind, each.field?.filled, each.sensitive === true]), [
    ["textarea", true, false],
    ["textarea", true, true],
    ["contenteditable", true, true],
    ["select", true, true],
  ]);
  assert.deepEqual([...sensitiveValues].sort(), ["2031", "masked editable text", "secret paragraph"]);
});

test("hidden elements, hidden inputs and input buttons; user-modify editors are fields; the builder budget counts the rest", () => {
  const snap = snapshot([
    { url: "https://a.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "A", parent: 0, attrs: { href: "/hidden" }, laidOut: false },
      { type: 1, name: "A", parent: 0, attrs: { href: "/invisible" }, style: { visibility: "hidden" } },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "csrf" }, value: "tok123" },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "submit", value: "Send" } },
      { type: 1, name: "DIV", parent: 0, style: { modify: "read-write" } },
      { type: 3, parent: 5, text: "designMode typing" },
      { type: 1, name: "P", parent: 0 },
      { type: 3, parent: 7, text: "one" },
      { type: 3, parent: 7, text: "two" },
      { type: 3, parent: 7, text: "three" },
    ] },
  ]);
  const ax: AxNode[] = [{ backendDOMNodeId: 5, role: { value: "button" }, name: { value: "Send" } }];
  const { draft } = buildObservationDraft({ ref, surfaceGeneration: 1, title: "", snapshot: snap, ax, frameTree: { frame: { id: "F0", url: "https://a.example/" } }, isSensitiveField, maxDraftElements: 3 });
  const json = JSON.stringify(draft);
  for (const gone of ["/hidden", "/invisible", "tok123", "csrf", "designMode typing"]) assert.ok(!json.includes(gone), gone);
  assert.deepEqual(draft.elements.map((each) => [each.role, each.name ?? each.text ?? each.field?.kind]), [
    ["button", "Send"],
    ["generic", "contenteditable"],
    ["text", "one"],
  ]);
  assert.equal(draft.omittedCap, 2);
});

test("end to end: draft -> finalize -> delivery; a page echo of a field value is masked", () => {
  const echo = snapshot([
    { url: "https://shop.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "password" }, value: "Zq8Wn4Tr6" },
      { type: 3, parent: 0, text: "You typed Zq8Wn4Tr6" },
    ] },
  ]);
  const { draft, sensitiveValues } = build(echo, [], { frame: { id: "F0", url: "https://shop.example/" } });
  const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  sessions.remember("env:t", sensitiveValues);
  const observation = finalizeObservation(draft, sessions.masking("env:t") as ObservationMasking);
  const delivery = sessions.admit("env:t", observationSlots(observation));
  assert.ok(!("kind" in delivery));
  assert.ok(!JSON.stringify(observation).includes("Zq8Wn4Tr6"));
});

test("hidden sensitive fields still feed masking: display:none password, hidden pin, type=hidden token (review P1-2 on 3980533)", () => {
  const snap = snapshot([
    { url: "https://a.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "password" }, value: "Hid3PassWd", laidOut: false },
      { type: 1, name: "INPUT", parent: 0, attrs: { autocomplete: "one-time-code" }, value: "8642", style: { visibility: "hidden" } },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "token" }, value: "tok-AbC123" },
      { type: 1, name: "P", parent: 0 },
      { type: 3, parent: 4, text: "echo Hid3PassWd 8642 tok-AbC123" },
    ] },
  ]);
  const { sensitiveValues } = build(snap, [], { frame: { id: "F0", url: "https://a.example/" } });
  assert.deepEqual([...sensitiveValues].sort(), ["8642", "Hid3PassWd", "tok-AbC123"]);
});

test("aria-labelledby onto multi-paragraph typed text is caught with whitespace collapsed (review P1-3 on 3980533)", () => {
  const snap = snapshot([
    { url: "https://a.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "DIV", parent: 0, attrs: { contenteditable: "true", id: "note" } },
      { type: 1, name: "P", parent: 1 },
      { type: 3, parent: 2, text: "first para" },
      { type: 1, name: "P", parent: 1 },
      { type: 3, parent: 4, text: "second para" },
      { type: 1, name: "BUTTON", parent: 0, attrs: { "aria-labelledby": "note" } },
      { type: 1, name: "TEXTAREA", parent: 0, textValue: "line one here\nline two here" },
      { type: 1, name: "BUTTON", parent: 0 },
    ] },
  ]);
  const ax: AxNode[] = [
    { backendDOMNodeId: 7, role: { value: "button" }, name: { value: "first para second para" } },
    { backendDOMNodeId: 9, role: { value: "button" }, name: { value: "Send line two here" } },
  ];
  const { draft } = build(snap, ax, { frame: { id: "F0", url: "https://a.example/" } });
  const json = JSON.stringify(draft);
  for (const leak of ["first para", "second para", "line two here"]) assert.ok(!json.includes(leak), leak);
});

test("the closed-shadow omission on a fenced origin has its own id; the host keeps its id (review P3 on 3980533)", () => {
  const snap = snapshot([
    { url: "https://pay.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "A", parent: 0, attrs: { href: "/x", title: "Go" } },
      { type: 1, name: "SPAN", parent: 1, shadow: "closed" },
    ] },
  ]);
  const { draft } = build(snap, [{ backendDOMNodeId: 2, role: { value: "link" }, name: { value: "x" } }], { frame: { id: "F0", url: "https://pay.example/" } });
  const ids = draft.elements.map((each) => each.backendNodeId);
  assert.equal(new Set(ids).size, ids.length);
  assert.equal(draft.elements.find((each) => each.omitted === "closed_shadow")?.parentBackendNodeId, 2);
});

test("bounded name checks: 50k typed inputs and 50k named links build fast (review P1-1 on 3980533)", () => {
  const nodes: Spec[] = [{ type: 9, parent: -1 }];
  for (let i = 0; i < 50_000; i++) nodes.push({ type: 1, name: "INPUT", parent: 0, value: `typed value ${i}` });
  const ax: AxNode[] = [];
  for (let i = 0; i < 50_000; i++) {
    nodes.push({ type: 1, name: "A", parent: 0, attrs: { href: `/l${i}` } });
    ax.push({ backendDOMNodeId: nodes.length, role: { value: "link" }, name: { value: `link ${i}` } });
  }
  const snap = snapshot([{ url: "https://a.example/", frameId: "F0", nodes }]);
  const started = performance.now();
  const { draft } = build(snap, ax, { frame: { id: "F0", url: "https://a.example/" } });
  const elapsed = performance.now() - started;
  assert.ok(elapsed < 2000, `${elapsed} ms`);
  // Too many typed values: no AX names at all (attributes only), and the budget cut is counted.
  assert.ok(draft.elements.every((each) => each.name === undefined));
  assert.ok((draft.omittedCap ?? 0) > 0);
});

test("typed values with regex characters (emails, punctuation) are caught in names (review P1 on 5d4d1c1)", () => {
  const values = ["jun.kim@example.com", "Meet at 5pm?", "cost $40 (est.)", "a|b [x] {y} ^z\\w*+"];
  const nodes: Spec[] = [{ type: 9, parent: -1 }];
  const ax: AxNode[] = [];
  for (const value of values) {
    nodes.push({ type: 1, name: "INPUT", parent: 0, attrs: { type: "text" }, value });
    nodes.push({ type: 1, name: "BUTTON", parent: 0, attrs: { "aria-labelledby": "x" } });
    ax.push({ backendDOMNodeId: nodes.length, role: { value: "button" }, name: { value: `Send ${value}` } });
  }
  const { draft } = build(snapshot([{ url: "https://a.example/", frameId: "F0", nodes }]), ax, { frame: { id: "F0", url: "https://a.example/" } });
  const json = JSON.stringify(draft);
  for (const value of values) assert.ok(!json.includes(value.slice(0, 8)), value);
});

test("BD-216: non-typed inputs (checkbox/radio) and low-entropy boolean/short values never enter sensitiveValues", () => {
  const snap = snapshot([
    {
      url: "https://login.example/",
      frameId: "F0",
      nodes: [
        { type: 9, parent: -1 },
        // Checkboxes and radios with secret-like names/ids carry HTML default value "on"
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "checkbox", name: "show_password", id: "auto_auth" }, value: "on", checked: true },
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "radio", name: "auth" }, value: "on", checked: true },
        // Hidden inputs with boolean / short non-digit flags must not pollute sensitiveValues
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "auth_enabled" }, value: "true" },
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "secret_flag" }, value: "off" },
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "token_mode" }, value: "on" },
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "csrf_opt" }, value: "no" },
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "auth_lang" }, value: "en" },
        // Select with low-entropy boolean / short labels
        { type: 1, name: "SELECT", parent: 0, attrs: { name: "auth_mode" } },
        { type: 1, name: "OPTION", parent: 8, selected: true },
        { type: 3, parent: 9, text: "on" },
        // Real hidden CSRF token and password MUST still be collected
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "csrf_token" }, value: "csrf-RealToken99" },
        { type: 1, name: "INPUT", parent: 0, attrs: { type: "password", name: "pw" }, value: "MyRealPass42!" },
        { type: 1, name: "P", parent: 0 },
        { type: 3, parent: 13, text: "Documentation: Toggle strong style. Like this one!" },
      ],
    },
  ]);
  // Even if a custom classifier mistakenly returns true for every field, NOT_TYPED_INPUTS must still be skipped.
  const alwaysSensitive = buildObservationDraft({
    ref,
    surfaceGeneration: 1,
    title: "Login",
    snapshot: snap,
    ax: [],
    frameTree: { frame: { id: "F0", url: "https://login.example/" } },
    isSensitiveField: () => true,
  });
  assert.deepEqual([...alwaysSensitive.sensitiveValues].sort(), ["MyRealPass42!", "csrf-RealToken99"]);

  const { draft, sensitiveValues } = build(snap, [], { frame: { id: "F0", url: "https://login.example/" } });
  assert.deepEqual([...sensitiveValues].sort(), ["MyRealPass42!", "csrf-RealToken99"]);
  assert.equal(draft.elements.find((each) => each.field?.kind === "checkbox")?.sensitive, undefined);
  assert.equal(draft.elements.find((each) => each.field?.kind === "radio")?.sensitive, undefined);

  // End-to-end: prose containing "on" is completely untouched!
  const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  sessions.remember("env:t", sensitiveValues);
  const observation = finalizeObservation(draft, sessions.masking("env:t") as ObservationMasking);
  const delivery = sessions.admit("env:t", observationSlots(observation));
  assert.ok(!("kind" in delivery), JSON.stringify(delivery));
  const textRun = observation.elements.find((each) => each.role === "text")?.text;
  assert.equal(textRun, "Documentation: Toggle strong style. Like this one!");
});

test("NEW-P2-INLINE-PDF-READ-EMPTY: detects extensionless PDFs via frameTree mimeType, chrome-pdf embed, or Chromium PDF viewer child frame", () => {
  const emptyDoc = snapshot([
    {
      url: "https://docs.example.test/download?id=99",
      frameId: "F0",
      nodes: [
        { type: 1, name: "HTML", parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
      ],
    },
  ]);

  // 1. Extensionless URL with Page.getFrameTree frame.mimeType = "application/pdf"
  const fromMime = build(emptyDoc, [], {
    frame: { id: "F0", url: "https://docs.example.test/download?id=99", mimeType: "application/pdf" },
  });
  assert.equal(fromMime.draft.contentType, "application/pdf");

  // 2. Chromium built-in PDF viewer child frame (chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/)
  const fromViewerFrame = build(emptyDoc, [], {
    frame: { id: "F0", url: "https://docs.example.test/download?id=100" },
    childFrames: [
      {
        frame: {
          id: "F_PDF",
          parentId: "F0",
          url: "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html",
        },
      },
    ],
  });
  assert.equal(fromViewerFrame.draft.contentType, "application/pdf");

  // 3. <embed type="application/x-google-chrome-pdf"> on an extensionless URL
  const chromePdfEmbed = snapshot([
    {
      url: "https://docs.example.test/download?id=101",
      frameId: "F0",
      nodes: [
        { type: 1, name: "HTML", parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 1, name: "EMBED", parent: 1, attrs: { type: "application/x-google-chrome-pdf" } },
      ],
    },
  ]);
  const fromEmbed = build(chromePdfEmbed, [], {
    frame: { id: "F0", url: "https://docs.example.test/download?id=101" },
  });
  assert.equal(fromEmbed.draft.contentType, "application/pdf");
});

test("observe() shows an empty text field's placeholder beside its name, never a filled, sensitive or duplicate one", () => {
  const form = snapshot([
    { url: "https://shop.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "email", placeholder: "name@example.com" } },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "search", placeholder: "Search docs" } },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "text", placeholder: "City" }, value: "Seoul" },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "password", placeholder: "Your password" } },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "checkbox", placeholder: "odd" } },
      { type: 1, name: "TEXTAREA", parent: 0, attrs: { placeholder: "  Write   a note " } },
    ] },
  ]);
  const ax: AxNode[] = [
    { backendDOMNodeId: 2, role: { value: "textbox" }, name: { value: "Email" } },
    { backendDOMNodeId: 3, role: { value: "searchbox" }, name: { value: "Search docs" } },
    { backendDOMNodeId: 4, role: { value: "textbox" }, name: { value: "City" } },
    { backendDOMNodeId: 6, role: { value: "checkbox" }, name: { value: "Agree" } },
    { backendDOMNodeId: 7, role: { value: "textbox" }, name: { value: "Note" } },
  ];
  const { draft } = build(form, ax, { frame: { id: "F0", url: "https://shop.example/" } });
  const hints = draft.elements.filter((each) => each.field).map((each) => [each.name ?? "", each.field?.placeholder ?? null]);
  assert.deepEqual(hints, [
    ["Email", "name@example.com"],
    ["Search docs", null], // the name already says it
    ["City", null], // filled: the prompt is not on screen
    ["", null], // password: sensitive
    ["Agree", null], // not a text field
    ["Note", "Write a note"],
  ]);
  const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  const observation = finalizeObservation(draft, sessions.masking("env:t") as ObservationMasking);
  assert.equal(observation.elements.find((each) => each.name === "Email")?.field?.placeholder, "name@example.com");
  assert.ok(observationSlots(observation).some((slot) => slot.get() === "name@example.com"), "the delivery check reads the placeholder");
});

test("a placeholder that echoes a typed value is left out", () => {
  const echo = snapshot([
    { url: "https://shop.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "password" }, value: "Zq8Wn4Tr6" },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "text", placeholder: "Last: Zq8Wn4Tr6" } },
    ] },
  ]);
  const { draft, sensitiveValues } = build(echo, [{ backendDOMNodeId: 3, role: { value: "textbox" }, name: { value: "Hint" } }], { frame: { id: "F0", url: "https://shop.example/" } });
  const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  sessions.remember("env:t", sensitiveValues);
  const observation = finalizeObservation(draft, sessions.masking("env:t") as ObservationMasking);
  const delivery = sessions.admit("env:t", observationSlots(observation));
  assert.ok(!("kind" in delivery));
  assert.ok(!JSON.stringify(observation).includes("Zq8Wn4Tr6"));
  assert.equal(observation.elements.find((each) => each.name === "Hint")?.field?.placeholder, undefined);
});
