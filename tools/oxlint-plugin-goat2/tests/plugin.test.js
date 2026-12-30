// @ts-check
// The plugin entry point: the rule names .oxlintrc.json refers to, and the metadata oxlint and editors read.

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import plugin from "../src/index.js";

const RULES = [
  "store-selector-hygiene",
  "ime-enter-guard",
  "no-quadratic-buffer-concat",
  "no-inline-schema-compile",
  "no-raw-host-wire-bypass",
  "no-unregistered-mcp-tool",
  "no-hermes-unsupported-apis",
  "no-ambiguous-react-keys",
];

describe("@goat2/oxlint-plugin", () => {
  it("is named goat2 and exports exactly the eight rules", () => {
    assert.equal(plugin.meta?.name, "goat2");
    assert.deepEqual(Object.keys(plugin.rules).sort(), [...RULES].sort());
  });

  it("gives every rule a description, messages, an options schema and create()", () => {
    for (const name of RULES) {
      const rule = /** @type {any} */ (plugin.rules[name]);
      assert.equal(typeof rule.create, "function", name);
      assert.equal(typeof rule.meta.docs.description, "string", name);
      assert.ok(Object.keys(rule.meta.messages).length > 0, name);
      assert.equal(rule.meta.schema[0].additionalProperties, false, name);
      assert.deepEqual(rule.meta.schema[0].properties.checkTests, { type: "boolean" }, name);
    }
  });
});
