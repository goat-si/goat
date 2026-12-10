import assert from "node:assert/strict";
import { test } from "node:test";
import { filterDraftElements } from "./AutomationSecretFence.ts";

const elements = [
  { backendNodeId: 1, parentBackendNodeId: null, role: "button", name: "Save", text: "Changes" },
  { backendNodeId: 2, parentBackendNodeId: null, role: "button", name: "Save", text: "Other" },
  { backendNodeId: 3, parentBackendNodeId: null, role: "textbox", name: "Save", text: "Changes", sensitive: true },
];
test("query matches all fields case-insensitively and does not match sensitive text", () => {
  assert.deepEqual(filterDraftElements(elements, { query: { role: "BUT", name: "sav", text: "E CHANG" } }).map(e => e.backendNodeId), [1]);
  assert.deepEqual(filterDraftElements(elements, { query: { text: "changes" } }).map(e => e.backendNodeId), [1]);
  assert.deepEqual(filterDraftElements(elements, { query: { role: "text" } }).map(e => e.backendNodeId), [3]);
});
