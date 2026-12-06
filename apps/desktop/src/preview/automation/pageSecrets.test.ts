// BD-216 regression tests for pageSecrets.ts:
// - dottedPattern length floor & word-boundary matching for short values / numeric OTPs
// - redactValue preserves JSON object keys (never corrupts keys like fcInfo.buttons)
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { dottedPattern, MASKED_VALUE, maskSecrets, protectedNumbers, redactValue } from "./pageSecrets.ts";

test("BD-216: dottedPattern never compiles global substring regexes for <4-char non-digit strings like 'on'", () => {
  // 1-2 char non-digit tokens (e.g., HTML checkbox default "on") must not compile any pattern.
  assert.equal(dottedPattern(["on"]), undefined);
  assert.equal(dottedPattern(["no", "en", "a"]), undefined);

  // 3-char non-digit strings match only on word boundaries (never word:false substring).
  const threeChar = dottedPattern(["k7q"]);
  assert.ok(threeChar !== undefined);
  const maskThree = maskSecrets(threeChar, []);
  assert.equal(maskThree("see k7q now"), `see ${MASKED_VALUE} now`);
  assert.equal(maskThree("prefixk7qsuffix"), "prefixk7qsuffix");

  // Full 4+ char secrets still match as substrings everywhere, while "on" never corrupts prose.
  const mixed = dottedPattern(["on", "hunter2"]);
  assert.ok(mixed !== undefined);
  const maskMixed = maskSecrets(mixed, []);
  assert.equal(
    maskMixed("Documentation Toggle strong style Like this one! Selection Diamond utm_content"),
    "Documentation Toggle strong style Like this one! Selection Diamond utm_content",
  );
  assert.equal(maskMixed("prefixhunter2suffix"), `prefix${MASKED_VALUE}suffix`);
});

test("BD-216: dottedPattern uses word boundaries for short numeric OTP/PINs", () => {
  const pattern = dottedPattern(["987", "7788", "481516"]);
  assert.ok(pattern !== undefined);
  const mask = maskSecrets(pattern, []);
  // Standalone / delimited numeric codes are masked.
  assert.equal(mask("cvc 987, pin: 7788, code=481516"), `cvc ${MASKED_VALUE}, pin: ${MASKED_VALUE}, code=${MASKED_VALUE}`);
  // Embedded digits inside longer IDs / prices / numbers are NOT corrupted.
  assert.equal(mask("order19870 ref977881 id9948151600"), "order19870 ref977881 id9948151600");
});

test("BD-216: redactValue redacts string and numeric values only and never corrupts JSON object keys", () => {
  // Even with a mask function that would replace "on", object keys must stay intact (fixes fcInfo.buttons -> fcInfo["butt••••••••s"]).
  const aggressiveMask = (text: string) => text.replaceAll("on", MASKED_VALUE).replaceAll("hunter2", MASKED_VALUE);
  const input = {
    fcInfo: {
      buttons: ["next", "hunter2"],
      calTitle: "Toggle strong",
      eventCount: 481516,
      section: { option: "secret hunter2" },
    },
  };
  const out = redactValue(input, aggressiveMask, protectedNumbers(["481516"])) as {
    fcInfo: {
      buttons: string[];
      calTitle: string;
      eventCount: string;
      section: { option: string };
    };
  };
  // Every JSON key is preserved verbatim.
  assert.ok("buttons" in out.fcInfo, JSON.stringify(out));
  assert.ok("section" in out.fcInfo, JSON.stringify(out));
  assert.ok("option" in out.fcInfo.section, JSON.stringify(out));
  // Values are still masked.
  assert.deepEqual(out.fcInfo.buttons, ["next", MASKED_VALUE]);
  assert.equal(out.fcInfo.eventCount, MASKED_VALUE);
  assert.equal(out.fcInfo.section.option, `secret ${MASKED_VALUE}`);
});
