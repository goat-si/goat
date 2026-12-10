import assert from "node:assert/strict";
import { test } from "node:test";
import { filterDraftElements, filterObservationByQuery } from "./AutomationSecretFence.ts";

const elements = [
  { backendNodeId: 1, parentBackendNodeId: null, role: "button", name: "Save", text: "Changes" },
  { backendNodeId: 2, parentBackendNodeId: null, role: "button", name: "Save", text: "Other" },
  { backendNodeId: 3, parentBackendNodeId: null, role: "textbox", name: "Save", text: "Changes", sensitive: true },
];
test("the raw draft is filtered by role only, never by page text", () => {
  assert.deepEqual(filterDraftElements(elements, { query: { role: "BUT" } }).map(e => e.backendNodeId), [1, 2]);
  assert.deepEqual(filterDraftElements(elements, { query: { role: "text" } }).map(e => e.backendNodeId), [3]);
  assert.deepEqual(filterDraftElements(elements, { query: { text: "changes", name: "zzz" } }).map(e => e.backendNodeId), [1, 2, 3], "name and text wait for redaction");
});
test("name and text match the redacted observation only, so a guess at a secret never matches", () => {
  const finalized = {
    elements: [
      { role: "button", name: "Save", text: "Changes" },
      { role: "generic", text: "token [REDACTED]" },
      { role: "textbox", omitted: "sensitive" },
    ],
  };
  const texts = (query: { text?: string; name?: string }) => filterObservationByQuery(finalized, query).elements.map((e) => e.text ?? e.omitted ?? "");
  assert.deepEqual(texts({ text: "e chang", name: "sav" }), ["Changes"]);
  assert.deepEqual(texts({ text: "token" }), ["token [REDACTED]"]);
  assert.deepEqual(texts({ text: "s3cr" }), [], "a substring of the redacted value finds nothing");
  assert.deepEqual(texts({ name: "" + "save" }), ["Changes"]);
  assert.equal(filterObservationByQuery(finalized, undefined), finalized);
});
