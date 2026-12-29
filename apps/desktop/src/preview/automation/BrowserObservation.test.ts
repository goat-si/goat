import { strict as assert } from "node:assert";
import { test } from "node:test";
import { snapshot } from "./testing/browserSnapshot.test.harness.ts";
import { isSensitiveField } from "@goat2/secret-redaction";
import { buildObservationDraft, type AxNode } from "./ObservationDraftBuilder.ts";
import type { Observation } from "./Observation.ts";
import { findByRoleSelector, parseRoleSelector } from "../../screen/ScreenTabVerify.ts";

const REF = { threadId: "local:b5", tabId: "tab-b5", generation: 1 } as const;

test("B5.2: revives ELEMENT_STATES (offscreen, occluded, focused, active, pointer, mixed, collapsed, readonly, required, invalid, modal) and canvas", () => {
  const snap = snapshot([
    {
      url: "https://app.example/dashboard",
      frameId: "F0",
      scrollOffsetX: 0,
      scrollOffsetY: 0,
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0, bounds: [0, 0, 1280, 2000], paintOrder: 1 },
        // 2: Covered button underneath opaque fixed modal
        { type: 1, name: "BUTTON", parent: 1, attrs: { "aria-expanded": "false" }, bounds: [100, 100, 120, 40], paintOrder: 5, styles: { cursor: "pointer" } },
        // 3: Offscreen button below viewport (y=1500 > vh=800)
        { type: 1, name: "BUTTON", parent: 1, attrs: { "aria-current": "page" }, bounds: [100, 1500, 120, 40], paintOrder: 6 },
        // 4: Focused readonly required invalid textbox
        { type: 1, name: "INPUT", parent: 1, attrs: { type: "text", readonly: "", required: "", "aria-invalid": "true" }, bounds: [20, 20, 200, 30], paintOrder: 7 },
        // 5: Mixed checkbox
        { type: 1, name: "INPUT", parent: 1, attrs: { type: "checkbox", "aria-checked": "mixed" }, bounds: [20, 60, 20, 20], paintOrder: 8 },
        // 6: Canvas node
        { type: 1, name: "CANVAS", parent: 1, bounds: [500, 20, 320, 180], paintOrder: 9 },
        // 7: Opaque fixed modal covering node 2 (100..220, 100..140)
        {
          type: 1,
          name: "DIV",
          parent: 1,
          attrs: { role: "dialog", "aria-modal": "true" },
          bounds: [80, 80, 300, 200],
          paintOrder: 50,
          styles: { position: "fixed", backgroundColor: "rgb(255, 255, 255)", opacity: "1" },
        },
        // 8: Child button inside the modal (same DOM branch -> must NOT be occluded by its own ancestor modal!)
        { type: 1, name: "BUTTON", parent: 7, bounds: [110, 110, 80, 30], paintOrder: 51 },
      ],
    },
  ], 1, true);
  const ax: AxNode[] = [
    { backendDOMNodeId: 3, role: { value: "button" }, name: { value: "Behind Modal" } },
    { backendDOMNodeId: 4, role: { value: "button" }, name: { value: "Far Below" } },
    {
      backendDOMNodeId: 5,
      role: { value: "textbox" },
      name: { value: "Email" },
      properties: [{ name: "focused", value: { value: true } }],
    },
    { backendDOMNodeId: 6, role: { value: "checkbox" }, name: { value: "Select all" } },
    { backendDOMNodeId: 8, role: { value: "dialog" }, name: { value: "Confirm" } },
    { backendDOMNodeId: 9, role: { value: "button" }, name: { value: "Modal OK" } },
  ];
  const { draft } = buildObservationDraft({
    ref: REF, surfaceGeneration: 1, title: "Dashboard", snapshot: snap, ax,
    frameTree: { frame: { id: "F0", url: "https://app.example/dashboard" } },
    isSensitiveField,
    viewport: { width: 1280, height: 800 },
  });

  for (const [name, states] of [
    ["Behind Modal", ["occluded", "pointer", "collapsed"]], ["Far Below", ["offscreen", "active"]],
    ["Email", ["focused", "readonly", "required", "invalid"]], ["Select all", ["mixed"]],
  ] as const) {
    const element = draft.elements.find(e => e.name === name);
    for (const state of states) assert.ok(element?.states?.includes(state), `${name} should be ${state}`);
  }
  const canvas = draft.elements.find((e) => e.role === "canvas");
  assert.deepEqual(canvas?.bounds, { x: 500, y: 20, width: 320, height: 180 });
  const modal = draft.elements.find((e) => e.role === "dialog");
  assert.ok(modal?.states?.includes("modal"));
  const modalOk = draft.elements.find((e) => e.name === "Modal OK");
  assert.ok(modalOk && !modalOk.states?.includes("occluded"), "child inside modal must not be occluded by its own ancestor");
});

test("B5.3: unified parseRoleSelector and findByRoleSelector support substring default, NFC normalization, exact, and RegExp", () => {
  const obs = {
    version: 1, ref: REF, surfaceGeneration: 1, url: "https://app.example/", title: "App", frames: [],
    elements: [
      { frameId: "F0", backendNodeId: 10, parentBackendNodeId: null, role: "button", name: "Submit Order #42" },
      { frameId: "F0", backendNodeId: 11, parentBackendNodeId: null, role: "button", name: "한글 저장" },
    ],
    truncated: false,
    omitted: { total: 0, byReason: {} },
    limits: { maxElements: 100, maxTextChars: 1000, maxFrames: 10, maxSelected: 10, maxNameChars: 100, maxRunChars: 100, maxUrlChars: 100 },
  } as Observation;

  for (const [query, id] of [
    ['"submit order"', 10], ['"Submit Order" s', null], ['"Submit Order #42" s', 10],
    ["/order #\\d+$/i", 10], [JSON.stringify("한글 저장".normalize("NFD")), 11],
    ["/(?:submit|confirm)\\s+order\\s+(?<num>#\\d+)/i", 10],
  ] as const) {
    const selector = parseRoleSelector(`role=button[name=${query}]`);
    assert.ok(selector, query);
    const match = findByRoleSelector(obs, selector);
    if (id === null) assert.equal(match, null);
    else assert.equal(match?.backendNodeId, id, query);
  }
  for (const pattern of ["a{1,100}", "(?=a)a", "(a)\\1", "(a{64}){64}", "((((((?:){64}){64}){64}){64}){64}){64}"]) {
    assert.equal(parseRoleSelector(`role=button[name=/${pattern}/]`), null, pattern);
  }
  // Linear-time Thompson NFA evaluates all classical & flat ReDoS patterns on 1024-char adversarial input without backtracking
  const hostileObs = {
    ...obs,
    elements: [{ frameId: "F0", backendNodeId: 99, parentBackendNodeId: null, role: "button", name: `${"a".repeat(1023)}!` }],
  } as Observation;
  for (const pat of ["/(a+)+$/", "/^((a|a))+$/", "/a+a+a+a+a+a+a+a+b/", "/.*a.*a.*a.*a.*a.*a.*b/"]) {
    const parsed = parseRoleSelector(`role=button[name=${pat}]`);
    assert.ok(parsed, `linear NFA should accept regular pattern ${pat}`);
    assert.equal(findByRoleSelector(hostileObs, parsed), null);
  }
  // Astral Unicode literal under /u flag matches surrogate-pair emoji
  const emojiObs = {
    ...obs,
    elements: [{ frameId: "F0", backendNodeId: 77, parentBackendNodeId: null, role: "button", name: "Send 😀 now" }],
  } as Observation;
  const emojiRe = parseRoleSelector("role=button[name=/😀/u]");
  assert.ok(emojiRe);
  assert.equal(findByRoleSelector(emojiObs, emojiRe)?.backendNodeId, 77);
});
