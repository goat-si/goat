// B4 capture redaction hardening: [contenteditable], -webkit-text-security, and split text nodes.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { decideFrame } from "./CaptureRedaction.ts";

describe("B4 CaptureRedaction hardening", () => {
  it("masks split text nodes across adjacent spans and -webkit-text-security fields/texts", () => {
    const decision = decideFrame(
      {
        fields: [
          { index: 0, type: "text", autocomplete: null, name: "pin", id: null, value: "plain-text", maskedByCss: true },
          { index: 1, type: "contenteditable", autocomplete: null, name: null, id: null, ariaLabel: "API Key", value: "not-a-pattern" },
          { index: 2, type: "contenteditable", autocomplete: null, name: null, id: null, ariaLabel: "Comment", value: "safe comment" },
        ],
        texts: [
          { index: 0, text: "Prefix ", groupId: 1 },
          { index: 1, text: "sk-", groupId: 1 },
          { index: 2, text: "live0123456789abcdefXYZ", groupId: 1 },
          { index: 3, text: " suffix", groupId: 1 },
          { index: 4, text: "my-split-", groupId: 2 },
          { index: 5, text: "secret-9988", groupId: 2 },
          { index: 6, text: "styled-pin-1234", groupId: 3, maskedByCss: true },
          { index: 7, text: "Unrelated safe paragraph", groupId: 4 },
        ],
        used: 0,
        overflow: false,
      },
      { filledSecrets: ["my-split-secret-9988"] },
    );
    assert.deepEqual(decision.show, [2]);
    assert.deepEqual(decision.mask, [1, 2, 4, 5, 6]);
  });

  it("preserves whitespace separators across split secrets and filled secrets", () => {
    const jwt =
      "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
    const splitWithSpace = decideFrame(
      {
        fields: [],
        texts: [
          { index: 0, text: "Bearer", groupId: 1 },
          { index: 1, text: jwt, groupId: 1, leadingSep: " " },
          { index: 2, text: "my", groupId: 2 },
          { index: 3, text: "secret", groupId: 2, leadingSep: " " },
          { index: 4, text: "pass", groupId: 2, leadingSep: " " },
        ],
        used: 180,
        overflow: false,
      },
      { filledSecrets: ["my secret pass"] },
    );
    assert.ok(splitWithSpace.mask.includes(1));
    assert.ok(splitWithSpace.mask.includes(2) && splitWithSpace.mask.includes(3) && splitWithSpace.mask.includes(4));
  });
});
