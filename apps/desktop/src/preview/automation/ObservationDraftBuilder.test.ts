// Security & DoS-bound guards for ObservationDraftBuilder: typed-text/closed-shadow name stripping, hidden sensitive fields, aria-labelledby, 50k bound.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { isSensitiveField, redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import { buildObservationMasking, collectSafeOopifObservations, DEFAULT_OBSERVATION_LIMITS } from "./Observation.ts";
import { maskThenFilter } from "./observationDelivery.ts";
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
  laidOut?: boolean;
  style?: { visibility?: string; security?: string; modify?: string };
};

function snapshot(documents: Array<{ url: string; frameId: string; nodes: Spec[] }>): DomSnapshot {
  const strings: string[] = [];
  const index = new Map<string, number>();
  const s = (value: string) => {
    if (value === "") return -1; // as Chromium does
    const at = index.get(value);
    if (at !== undefined) return at;
    strings.push(value);
    index.set(value, strings.length - 1);
    return strings.length - 1;
  };
  let backend = 1;
  return {
    strings,
    documents: documents.map((doc) => {
      const layout = { nodeIndex: [] as number[], styles: [] as number[][], bounds: [] as number[][], text: [] as number[] };
      const inputValue = { index: [] as number[], value: [] as number[] };
      const textValue = { index: [] as number[], value: [] as number[] };
      const shadowRootType = { index: [] as number[], value: [] as number[] };
      const inputChecked = { index: [] as number[] };
      const optionSelected = { index: [] as number[] };
      doc.nodes.forEach((node, at) => {
        if (node.value !== undefined) (inputValue.index.push(at), inputValue.value.push(s(node.value)));
        if (node.textValue !== undefined) (textValue.index.push(at), textValue.value.push(s(node.textValue)));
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
          nodeName: doc.nodes.map((node) => s(node.name ?? (node.type === 3 ? "#text" : "#document"))),
          backendNodeId: doc.nodes.map(() => backend++),
          attributes: doc.nodes.map((node) => Object.entries(node.attrs ?? {}).flatMap(([k, v]) => [s(k), s(v)])),
          inputValue, textValue, inputChecked, optionSelected, shadowRootType,
        },
        layout,
      };
    }),
  };
}

const ref = { threadId: "env:t", tabId: "tab", generation: 1 };
const build = (snap: DomSnapshot, ax: AxNode[] = [], url = "https://a.example/") =>
  buildObservationDraft({ ref, surfaceGeneration: 1, title: "Shop", snapshot: snap, ax, frameTree: { frame: { id: "F0", url } } as FrameTreeNode, isSensitiveField });

test("strips typed text, closed-shadow text on fenced origins, multi-paragraph aria-labelledby, and regex metachars from names", () => {
  const snap = snapshot([
    { url: "https://pay.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "H1", parent: 0, attrs: { contenteditable: "true" } },
      { type: 3, parent: 1, text: "my typed draft" },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "text" }, value: "cost $40 (est.)" },
      { type: 1, name: "A", parent: 0, attrs: { href: "/y", "aria-label": "Account" } },
      { type: 1, name: "SPAN", parent: 4, shadow: "closed" },
      { type: 3, parent: 5, text: "closed host text", shadow: "closed" },
      { type: 1, name: "TEXTAREA", parent: 0, textValue: "line one here\nline two here" },
      { type: 1, name: "BUTTON", parent: 0 },
    ] },
  ]);
  const ax: AxNode[] = [
    { backendDOMNodeId: 2, role: { value: "heading" }, name: { value: "my typed draft" } },
    { backendDOMNodeId: 5, role: { value: "link" }, name: { value: "closed host text" } },
    { backendDOMNodeId: 9, role: { value: "button" }, name: { value: "Send line two here cost $40 (est.)" } },
  ];
  const { draft } = build(snap, ax, "https://pay.example/");
  const json = JSON.stringify(draft);
  for (const leak of ["my typed draft", "closed host text", "line two here", "cost $40"]) assert.ok(!json.includes(leak), leak);
  assert.equal(draft.elements.find((e) => e.href === "/y")?.name, "Account");
});

test("hidden sensitive fields, CSS text-security, and sensitive textareas feed sensitiveValues while checkbox defaults do not", () => {
  const snap = snapshot([
    { url: "https://a.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "password" }, value: "Hid3PassWd", laidOut: false },
      { type: 1, name: "INPUT", parent: 0, attrs: { autocomplete: "one-time-code" }, value: "8642", style: { visibility: "hidden" } },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "hidden", name: "token" }, value: "tok-AbC123" },
      { type: 1, name: "DIV", parent: 0, attrs: { contenteditable: "true" }, style: { security: "disc" } },
      { type: 3, parent: 4, text: "masked editable text" },
      { type: 1, name: "TEXTAREA", parent: 0, attrs: { name: "password" }, textValue: "secret paragraph" },
      { type: 1, name: "INPUT", parent: 0, attrs: { type: "checkbox", name: "show_password" }, value: "on", checked: true },
    ] },
  ]);
  const { sensitiveValues } = build(snap);
  assert.deepEqual([...sensitiveValues].sort(), ["8642", "Hid3PassWd", "masked editable text", "secret paragraph", "tok-AbC123"]);
});

test("masks page text drawn as dots, and every name built from it or from a field elsewhere on the page", () => {
  const dots = { security: "disc" };
  const snap = snapshot([
    { url: "https://a.example/", frameId: "F0", nodes: [
      { type: 9, parent: -1 },
      { type: 1, name: "P", parent: 0, style: dots },
      { type: 3, parent: 1, text: "rec0very words", style: dots },
      { type: 1, name: "BUTTON", parent: 0, attrs: { title: "77" } },
      { type: 1, name: "SPAN", parent: 3, style: dots },
      { type: 3, parent: 4, text: "77", style: dots },
      { type: 1, name: "SPAN", parent: 0, attrs: { id: "code" } },
      { type: 1, name: "INPUT", parent: 6, value: "42" },
      { type: 1, name: "A", parent: 0, attrs: { href: "/x", "aria-labelledby": "code" } },
      { type: 1, name: "A", parent: 0, attrs: { href: "/dots", title: "words" } },
      { type: 1, name: "DIV", parent: 0, attrs: { contenteditable: "true" } },
      { type: 3, parent: 0, text: "plain" },
      { type: 1, name: "INPUT", parent: 0, value: "991 7", attrs: { "aria-labelledby": "gone" } },
      { type: 1, name: "INPUT", parent: 0, value: "1987-06-05", attrs: { type: "date" }, laidOut: false },
      { type: 1, name: "A", parent: 0, attrs: { href: "/born", "aria-label": "Birthday" } },
      { type: 3, parent: 0, text: "x".repeat(300), style: dots },
      { type: 1, name: "DIV", parent: 0, attrs: { contenteditable: "" }, laidOut: false },
      { type: 1, name: "P", parent: 16, laidOut: false },
      { type: 1, name: "A", parent: 0, attrs: { href: "/note" } },
    ] },
  ]);
  const related = (value: string, backendDOMNodeId: number) => ({ value, sources: [{ type: "relatedElement", value: { value }, attributeValue: { relatedNodes: [{ backendDOMNodeId }] } }] });
  const ax: AxNode[] = [
    { nodeId: "4", backendDOMNodeId: 4, role: { value: "button" }, name: { value: "Show 77" } },
    { nodeId: "7", backendDOMNodeId: 7, role: { value: "generic" }, childIds: ["8"] },
    { nodeId: "8", backendDOMNodeId: 8, role: { value: "textbox" } },
    { nodeId: "9", backendDOMNodeId: 9, role: { value: "link" }, name: related("Code 42", 7) },
    { nodeId: "3", backendDOMNodeId: 3, role: { value: "StaticText" } },
    { nodeId: "10", backendDOMNodeId: 10, role: { value: "link" }, name: related("words", 3) },
    { nodeId: "11", backendDOMNodeId: 11, role: { value: "generic" }, properties: [{ name: "editable", value: { value: "richtext" } }] },
    { nodeId: "13", backendDOMNodeId: 13, role: { value: "textbox" }, name: related("인증번호", 99) },
    { nodeId: "14", backendDOMNodeId: 14, ignored: true, role: { value: "none" } },
    { nodeId: "15", backendDOMNodeId: 15, role: { value: "link" }, name: related("06 / 05 / 1987", 14) },
    // Chromium leaves the hidden editor itself out.
    { nodeId: "18", backendDOMNodeId: 18, ignored: true, role: { value: "none" } },
    { nodeId: "19", backendDOMNodeId: 19, role: { value: "link" }, name: related("Wv", 18) },
  ].map((node) => ({ ...node, frameId: "F0" }));
  const { draft, sensitiveValues } = build(snap, ax);
  assert.deepEqual(draft.elements.filter((e) => e.role === "text").map((e) => e.text), ["\u2022".repeat(8), "\u2022".repeat(8), "plain", "\u2022".repeat(8)]);
  assert.deepEqual(draft.elements.filter((e) => e.role !== "text").map((e) => [e.role, e.name]), [["button", undefined], ["textbox", undefined], ["link", undefined], ["link", undefined], ["textbox", undefined], ["textbox", undefined], ["link", "Birthday"], ["link", undefined]]);
  // A field known by its label alone stays a secret one after that label is dropped. Long dotted text is masked, not remembered.
  assert.equal(draft.elements.find((e) => e.backendNodeId === 13)?.sensitive, true);
  assert.deepEqual([...sensitiveValues].sort(), ["77", "991 7", "rec0very words", "rec0very words77"]);
});

test("bounded name checks: 50k typed inputs and 50k named links build within budget without leaking", () => {
  const nodes: Spec[] = [{ type: 9, parent: -1 }];
  const ax: AxNode[] = [];
  for (let i = 0; i < 50_000; i++) nodes.push({ type: 1, name: "INPUT", parent: 0, value: `typed value ${i}` });
  for (let i = 0; i < 50_000; i++) {
    nodes.push({ type: 1, name: "A", parent: 0, attrs: { href: `/l${i}` } });
    ax.push({ backendDOMNodeId: nodes.length, role: { value: "link" }, name: { value: `link ${i}` } });
  }
  const started = performance.now();
  const { draft } = build(snapshot([{ url: "https://a.example/", frameId: "F0", nodes }]), ax);
  assert.ok(performance.now() - started < 2000);
  assert.ok(draft.elements.every((e) => e.name === undefined));
  assert.ok((draft.omittedCap ?? 0) > 0);
});

test("a cut page or frame withholds its last elements only after masking, and says it was cut", async () => {
  const rows = Array.from({ length: 300 }, () => ({ type: 3 as const, parent: 0, text: "row" }));
  const split = ["zebra", "fish", "unread"].map((text) => ({ type: 3 as const, parent: 0, text }));
  const read = (frameId: string, url: string, before: Spec[], maxDraftElements: number) =>
    buildObservationDraft({ ref, surfaceGeneration: 1, title: "", snapshot: snapshot([{ url, frameId, nodes: [{ type: 9, parent: -1 }, ...before, ...split] }]), ax: [], frameTree: { frame: { id: frameId, url } }, isSensitiveField, maxDraftElements }).draft;
  const masking = buildObservationMasking({ fieldValues: ["zebrafish"], cookies: [], redactText, replacement: REDACTION_REPLACEMENT });
  const deliver = (draft: Parameters<typeof maskThenFilter>[0]) => maskThenFilter(draft, masking, DEFAULT_OBSERVATION_LIMITS, {});
  const child = read("embed", "https://embed.example/", rows, 301);
  const stitched = await collectSafeOopifObservations({
    baseDraft: read("F0", "https://a.example/", [], 10), send: async () => ({}), readFrame: async () => child.elements,
    attachedTargets: [{ type: "iframe", targetId: "embed", sessionId: "s", frameId: "embed", parentFrameId: "F0", url: "https://embed.example/", depth: 1, bounds: { x: 0, y: 0, width: 90, height: 90 } }],
  });
  for (const draft of [read("F0", "https://a.example/", rows, 301), { ...stitched, elements: stitched.elements.slice(3) }]) {
    const seen = deliver(draft);
    assert.equal(seen.elements.length, 45);
    assert.ok(seen.truncated && !JSON.stringify(seen).includes("zebra"));
  }
  // Half of a secret is masked while the other half is still there, even at the edge.
  const whole = deliver(read("F0", "https://a.example/", rows, 303));
  assert.deepEqual(whole.elements.slice(-3).map((el) => el.text), ["[REDACTED]", "[REDACTED]", "unread"]);
});
