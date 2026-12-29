// Security & schema-bound guards for Observation.ts: sensitive masking, split-slot masking, closed sets, bounded work, sensitive OOPIF origins.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import {
  buildObservationMasking,
  DEFAULT_OBSERVATION_LIMITS,
  finalizeLogs,
  finalizeObservation,
  isSensitiveOopifOrigin,
  MASK_LOOKAHEAD,
  scrubLogUrl,
  scrubUrlsInText,
  TRUNCATION_MARKER,
  type ObservationDraft,
  type ObservedElement,
} from "./Observation.ts";
import { dottedPattern, maskSecrets } from "./pageSecrets.ts";

const ref = { threadId: "t1", tabId: "tab1", generation: 1 };
const masking = {
  maskDynamic: maskSecrets(dottedPattern(["hunter2", "481516"]), [{ name: "sid", value: "s3ssionCookieValue42" }]),
  redactText,
  replacement: REDACTION_REPLACEMENT,
  lookahead: MASK_LOOKAHEAD,
};
const main = { frameId: "F0", parentFrameId: null, url: "https://shop.example/checkout" };
let next = 10;
const el = (over: Partial<ObservedElement> & { sensitive?: boolean }): ObservedElement & { sensitive?: boolean } => ({
  frameId: "F0", backendNodeId: next++, parentBackendNodeId: 1, role: "generic", ...over,
});
const draft = (elements: ReadonlyArray<ObservedElement & { sensitive?: boolean }>, over: Partial<ObservationDraft> = {}): ObservationDraft => ({
  ref, surfaceGeneration: 2, url: main.url, title: "Checkout", frames: [main], elements, ...over,
});
const leaks = (value: unknown, ...secrets: string[]) => secrets.filter((secret) => JSON.stringify(value).includes(secret));

test("masks sensitive fields, contenteditable, echoed values, encoded cookies, and split secrets across slots/logs", () => {
  const out = finalizeObservation(
    draft([
      el({ role: "textbox", name: "Password hunter2", text: "hunter2", field: { kind: "password", filled: true }, sensitive: true }),
      el({ role: "textbox", text: "otp 9 9 1 2", field: { kind: "contenteditable", filled: true }, sensitive: true }),
      el({ role: "text", text: "Your password hunter2 is weak; code 481516" }),
      el({ role: "text", text: "hun" }),
      el({ role: "text", text: "ter2" }),
      el({ role: "link", name: "debug", href: "https://shop.example/?sid=s3ssionCookieValue42" }),
      el({ role: "img", name: "logo", href: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==" }),
    ], { dialog: { type: "prompt", message: "Confirm hunter2?" } }),
    masking,
  );
  assert.deepEqual(leaks(out, "hunter2", "481516", "s3ssionCookieValue42", "otp 9 9 1 2", "iVBORw0KGgo"), []);
  assert.equal(out.elements[6]?.href, "data:image/png,…");

  const token = finalizeObservation(draft([], { title: "ghp_ABCDEFGHIJ", url: "KLMNOPQRSTUVWXYZabcdefghij0123" }), masking);
  assert.deepEqual(leaks(token, "ghp_ABCDEFGHIJ", "KLMNOPQRSTUVWXYZ"), []);

  const built = buildObservationMasking({ fieldValues: ["hunter2"], cookies: [{ name: "pref", value: "zebra/42!" }], redactText, replacement: REDACTION_REPLACEMENT });
  const encoded = finalizeObservation(draft([el({ role: "link", name: "a", href: "https://x.example/?q=zebra%2F42%21" })]), built);
  assert.deepEqual(leaks(encoded, "zebra"), []);

  const logs = finalizeLogs({
    ref, dropped: 0, since: 0,
    entries: [
      { seq: 1, timestamp: 1, kind: "console.log", text: "hun" },
      { seq: 2, timestamp: 2, kind: "console.log", text: "ter2" },
      { seq: 3, timestamp: 3, kind: "network_failed", text: "err", network: { method: "get", url: "https://u:pw@api.example/v1?token=s3ssionCookieValue42#frag" } },
    ],
  }, masking);
  assert.deepEqual(leaks(logs, "hunter2", "hun", "ter2", "s3ssionCookieValue42", "pw@", "frag"), []);
  assert.equal(scrubLogUrl("not a url"), "");
  assert.equal(scrubUrlsInText("at https://u:pw@a.test/app.js?t=secret:12:3").includes("secret"), false);
});

test("enforces closed schema sets, cross-origin frame redaction, and bounded work on huge drafts", () => {
  const out = finalizeObservation(
    draft(
      [
        el({ role: "hunter2", field: { kind: "hunter2" as never, filled: true }, states: ["focused", "secret-hunter2" as never] }),
        el({ frameId: "F1", role: "text", text: "pay secret" }),
        el({ role: "text", text: "a".repeat(100) + "hunter2" + "b".repeat(2_000_000) }),
      ],
      {
        dialog: { type: "hunter2" as never, message: "ok" },
        frames: [
          main,
          { frameId: "F1", parentFrameId: "F0", url: "https://pay.provider/secret?token=hunter2", omitted: "cross_origin" },
          { frameId: "hunter2 secret", parentFrameId: "F0" },
        ],
      },
    ),
    masking,
    { ...DEFAULT_OBSERVATION_LIMITS, maxRunChars: 103 },
  );
  assert.equal(out.elements[0]?.role, "generic");
  assert.equal(out.elements[0]?.field?.kind, "other");
  assert.deepEqual(out.elements[0]?.states, ["focused"]);
  assert.equal(out.dialog?.type, "alert");
  assert.equal(out.frames.length, 2);
  assert.ok(out.elements[1]?.text?.endsWith(TRUNCATION_MARKER));
  assert.deepEqual(leaks(out, "hunter2", "pay secret", "/secret"), []);

  const rejected = Array.from({ length: 100_000 }, () => el({ frameId: "nowhere", role: "text", text: "x" }));
  const bounded = finalizeObservation(draft(rejected), masking, { ...DEFAULT_OBSERVATION_LIMITS, maxElements: 10 });
  assert.equal(bounded.elements.length, 0);
  assert.equal(bounded.truncated, true);
});

test("BD-201: isSensitiveOopifOrigin excludes auth/payment/password-manager/fenced/invalid origins", () => {
  for (const sensitive of [
    "https://accounts.google.com",
    "https://js.stripe.com",
    "https://pay.kcp.co.kr",
    "https://vault.bitwarden.com",
    "null",
    "file:///etc/passwd",
    "not-a-url",
  ]) {
    assert.equal(isSensitiveOopifOrigin(sensitive), true, sensitive);
  }
  assert.equal(isSensitiveOopifOrigin("https://map.naver.com"), false);
});
