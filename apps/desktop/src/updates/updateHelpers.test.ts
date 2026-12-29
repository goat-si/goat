import { strict as assert } from "node:assert";
import { test } from "node:test";
import { describeUpdateErrorCause, isAbandonedCheckFailure } from "./updateFailures.ts";

test("failure descriptions redact URLs, credentials and later lines", () => {
  const error = Object.assign(new Error("GET https://example.com/private token=abc\nsecret second line"), {code: "ECONNRESET"});
  const result = describeUpdateErrorCause(error);
  assert.match(result, /ECONNRESET/);
  assert.doesNotMatch(result, /example\.com|abc|second line/);
  assert.equal(isAbandonedCheckFailure("Cannot check for updates: timeout", "download"), true);
  assert.equal(isAbandonedCheckFailure("Cannot check for updates: timeout", "check"), false);
});
