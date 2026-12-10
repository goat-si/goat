import assert from "node:assert/strict";
import { test } from "node:test";
import { filterObservationByQuery } from "./AutomationSecretFence.ts";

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
  assert.deepEqual(filterObservationByQuery(finalized, { role: "TEXT" }).elements.map((e) => e.role), ["textbox"], "a role-only query keeps withheld elements of that role");
});
