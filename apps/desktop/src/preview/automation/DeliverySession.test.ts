// The delivery session (DeliverySession.ts): cross-call / cross-tab fence, with P3-V's ruleset and v1's maskers.
import { strict as assert } from "node:assert";
import { randomBytes } from "node:crypto";
import { test } from "node:test";
import { redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import { createDeliverySessions, DEFAULT_DELIVERY_LIMITS, fragmentTokens } from "./DeliverySession.ts";
import { finalizeLogs, finalizeObservation, logsSlots, observationSlots, type ObservationDraft, type ObservationMasking } from "./Observation.ts";

const sessions = () => createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
type Sessions = ReturnType<typeof sessions>;
// A password known only to P3-B: random letters and digits, no pattern P3-V knows.
const randomSecret = () => "Q" + randomBytes(6).toString("hex");
const tab = (threadId: string, tabId: string) => ({ threadId, tabId, generation: 1 });
let node = 100;
const page = (threadId: string, tabId: string, texts: ReadonlyArray<string>): ObservationDraft => ({
  ref: tab(threadId, tabId),
  surfaceGeneration: 1,
  url: "https://site.example/",
  title: "Site",
  frames: [{ frameId: "F0", parentFrameId: null }],
  elements: texts.map((text) => ({ frameId: "F0", backendNodeId: node++, parentBackendNodeId: 1, role: "text", text })),
});
/** What the port does per observe(): finalize with the recipient's masking, then admit; the agent sees the JSON. */
const observe = (all: Sessions, draft: ObservationDraft) => {
  const masking = all.masking(draft.ref.threadId);
  if ("kind" in masking) return masking;
  const observation = finalizeObservation(draft, masking as ObservationMasking);
  const delivery = all.admit(draft.ref.threadId, observationSlots(observation));
  return "kind" in delivery ? delivery : { ...observation, delivery };
};
const seen = (results: ReadonlyArray<unknown>) => results.map((each) => JSON.stringify(each)).join("\n");

test("a random password split across separate observations, with unrelated text between, is never fully delivered", () => {
  const all = sessions();
  const secret = randomSecret();
  all.remember("thread1", [secret]);
  const parts = [secret.slice(0, 4), secret.slice(4, 8), secret.slice(8)];
  const results = parts.map((part, index) => observe(all, page("thread1", "tabA", ["Weather today " + index, part, "lorem ipsum dolor"])));
  assert.equal((results.at(-1) as { kind?: string }).kind, "refused", JSON.stringify(results.at(-1)));
  assert.equal((results.at(-1) as { reason?: string }).reason, "redaction_refused");
  const delivered = seen(results);
  assert.ok(!parts.every((part) => delivered.includes(part)), "every fragment reached the agent");
});

test("across tab A and tab B of one thread the fence is shared; another thread is another recipient", () => {
  const all = sessions();
  const secret = randomSecret();
  all.remember("thread1", [secret]);
  const first = observe(all, page("thread1", "tabA", [secret.slice(0, 6), "unrelated words here"]));
  assert.ok(!("kind" in first && first.kind === "refused"));
  const second = observe(all, page("thread1", "tabB", ["more unrelated words", secret.slice(6)]));
  assert.equal((second as { reason?: string }).reason, "redaction_refused");
  // Thread 2 never learned the secret, so its pages are not fenced by thread 1's memory.
  const other = observe(all, page("thread2", "tabC", [secret.slice(6)]));
  assert.ok("delivery" in other && other.delivery.recipient === "thread2");
});

test("a refused delivery records nothing: the same fragment alone later is still the only one known", () => {
  const all = sessions();
  const secret = "Zq8Wn4Tr6Yp2";
  all.remember("t", [secret]);
  assert.ok("delivery" in observe(all, page("t", "a", ["Zq8Wn4"])));
  const refused = observe(all, page("t", "a", ["Tr6Yp2", "and Zq8"]));
  assert.equal((refused as { kind?: string }).kind, "refused");
  // Tr6Yp2 was not recorded: delivering the first half again is fine, and the second half is still refused.
  assert.ok("delivery" in observe(all, page("t", "a", ["Zq8Wn4 again"])));
  assert.equal((observe(all, page("t", "a", ["Tr6Yp2"])) as { kind?: string }).kind, "refused");
});

test("a value split at a call boundary in stream order is caught by the delivered tail, even under 3 characters", () => {
  const all = sessions();
  const secret = "Mx3Kd9Lp";
  all.remember("t", [secret]);
  const first = observe(all, page("t", "a", ["see Mx"]));
  assert.ok("delivery" in first);
  // The next delivery starts with the rest (its title comes first in output order).
  const second = observe(all, { ...page("t", "a", ["is it"]), title: "3Kd9Lp" });
  assert.ok("delivery" in second);
  assert.equal(second.title, REDACTION_REPLACEMENT);
});

test("encoded forms: URL-encoded fragments in either hex case count toward the value", () => {
  const all = sessions();
  all.remember("t", ["zebra/42!fox"]);
  assert.ok("delivery" in observe(all, page("t", "a", ["q=zebra%2f42"])));
  assert.equal((observe(all, page("t", "a", ["then %21fox"])) as { kind?: string }).kind, "refused");
});

test("numeric spellings: an OTP's digits in hex or with separators complete its coverage", () => {
  const all = sessions();
  all.remember("t", ["481516"]);
  assert.equal((observe(all, page("t", "a", ["code 0x758ec"])) as { kind?: string }).kind, "refused");
  const fresh = sessions();
  fresh.remember("t", ["481516"]);
  assert.ok("delivery" in observe(fresh, page("t", "a", ["ref 481-"])));
  assert.equal((observe(fresh, page("t", "a", ["then -516"])) as { kind?: string }).kind, "refused");
  assert.ok(fragmentTokens("4.81516e5").includes("481516"));
});

test("logs pass the same session", () => {
  const all = sessions();
  all.remember("t", ["Hv5Rt8Ws"]);
  assert.ok("delivery" in observe(all, page("t", "a", ["Hv5Rt"])));
  const masking = all.masking("t") as ObservationMasking;
  const logs = finalizeLogs({ ref: tab("t", "a"), entries: [{ seq: 1, timestamp: 1, kind: "console.log", text: "x 8Ws" }], dropped: 0, since: 0 }, masking);
  assert.equal((all.admit("t", logsSlots(logs)) as { kind?: string }).kind, "refused");
});

test("P3-V prefix projection: the first part of a token P3-V would redact is masked", () => {
  const all = sessions();
  const out = observe(all, page("t", "a", ["token ghp_ABCDEFGHIJ end"]));
  assert.ok("delivery" in out);
  assert.ok(!seen([out]).includes("ghp_ABCDEFGHIJ"), seen([out]));
  assert.ok(seen([out]).includes("token"));
});

test("ordinary text is never refused or masked: unrelated pages pass and seq grows; only the first delivery is a reset", () => {
  const all = sessions();
  all.remember("t", ["hunter2xyz"]);
  const a = observe(all, page("t", "a", ["The hunter returned home", "xyz corp quarterly report", "enter the 2nd floor"]));
  const b = observe(all, page("t", "b", ["Another ordinary page"]));
  assert.ok("delivery" in a && "delivery" in b);
  assert.deepEqual([a.delivery.seq, a.delivery.historyReset, b.delivery.seq, b.delivery.historyReset], [1, true, 2, false]);
  assert.ok(seen([a]).includes("The hunter returned home"));
});

test("host restart with the desktop alive keeps the session (it lives in P3-B, not the host)", () => {
  const all = sessions();
  const secret = randomSecret();
  all.remember("t", [secret]);
  assert.ok("delivery" in observe(all, page("t", "a", [secret.slice(0, 6)])));
  // The host reconnects: same desktop process, same sessions object; the fence still holds.
  const after = observe(all, page("t", "a", [secret.slice(6)]));
  assert.equal((after as { kind?: string }).kind, "refused");
});

test("caps fail closed: too many values or recipients answer redaction_history_lost", () => {
  const small = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT, limits: { ...DEFAULT_DELIVERY_LIMITS, maxRecipients: 1, maxValues: 2 } });
  assert.equal(small.remember("t", ["aaaaaa1", "bbbbbb2"]), true);
  assert.equal(small.remember("t", ["cccccc3"]), false);
  assert.equal((small.masking("t") as { reason?: string }).reason, "redaction_history_lost");
  assert.equal((small.admit("t", []) as { reason?: string }).reason, "redaction_history_lost");
  // One live recipient at a time: u takes the slot t lost, v is refused.
  assert.equal(small.remember("u", ["dddddd4"]), true);
  assert.equal((small.masking("v") as { reason?: string }).reason, "redaction_history_lost");
  small.forget("u");
  assert.equal((small.masking("u") as { reason?: string }).reason, "redaction_history_lost");
  assert.equal((small.masking("t") as { reason?: string }).reason, "redaction_history_lost");
});

test("strict mode (after a reset, until the tab navigates): fields and editable elements carry no text or state", () => {
  const all = sessions();
  const masking = all.masking("t") as ObservationMasking;
  const draft: ObservationDraft = {
    ...page("t", "a", ["Visible paragraph"]),
    elements: [
      { frameId: "F0", backendNodeId: 1, parentBackendNodeId: null, role: "text", text: "Visible paragraph" },
      { frameId: "F0", backendNodeId: 2, parentBackendNodeId: null, role: "textbox", name: "Note", text: "typed before restart", field: { kind: "contenteditable", filled: true } },
      { frameId: "F0", backendNodeId: 3, parentBackendNodeId: null, role: "combobox", name: "Plan", field: { kind: "select", filled: true, selected: ["Gold"], checked: true } },
    ],
  };
  const out = finalizeObservation(draft, masking, undefined, { strict: true });
  assert.equal(out.elements[0]?.text, "Visible paragraph");
  assert.deepEqual(out.elements[1], { frameId: "F0", backendNodeId: 2, parentBackendNodeId: null, role: "textbox", omitted: "strict", field: { kind: "contenteditable", filled: true } });
  assert.deepEqual(out.elements[2]?.field, { kind: "select", filled: true });
  assert.equal(out.omitted.byReason.strict, 2);
});

test("a protected value longer than the default lookahead is masked whole, never its first part (review P1-1 on 13dc2f5)", () => {
  const all = sessions();
  const long = Array.from({ length: 600 }, (_, i) => "Kq" + (i % 97).toString(36) + "Zx9w").join("").slice(0, 6000);
  assert.equal(all.remember("t", [long]), true);
  const out = observe(all, { ...page("t", "a", ["body"]), title: long });
  assert.ok("delivery" in out, JSON.stringify(out).slice(0, 200));
  assert.ok(!out.title.includes(long.slice(0, 64)), out.title.slice(0, 80));
});

test("a value learned after its fragments were delivered still cannot be completed (review P1-2 on 13dc2f5)", () => {
  const all = sessions();
  assert.ok("delivery" in observe(all, page("t", "a", ["abcdef"])));
  all.remember("t", ["abcdef123456"]);
  assert.equal((observe(all, page("t", "a", ["123456"])) as { kind?: string }).kind, "refused");
});

test("when the delivered-token history is full, learning a new value fails closed", () => {
  const all = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT, limits: { ...DEFAULT_DELIVERY_LIMITS, maxHistoryTokens: 3 } });
  assert.ok("delivery" in observe(all, page("t", "a", ["alpha bravo charlie delta echo"])));
  assert.equal(all.remember("t", ["Zq8Wn4Tr6Yp2"]), false);
  assert.equal((all.masking("t") as { reason?: string }).reason, "redaction_history_lost");
});

test("value size caps are checked before encoding (review P2-3 on 13dc2f5)", () => {
  const all = sessions();
  assert.equal(all.remember("t", ["x".repeat(DEFAULT_DELIVERY_LIMITS.maxValueChars + 1)]), false);
  assert.equal((all.masking("t") as { reason?: string }).reason, "redaction_history_lost");
  const many = sessions();
  assert.equal(many.remember("u", Array.from({ length: 100 }, (_, i) => "v".repeat(16_000) + i)), false);
});

test("3-, 4- and 5-character values: overlapping fragments across calls cannot complete them (P3-S recheck of 13dc2f5)", () => {
  const all = sessions();
  all.remember("t", ["k7q", "ab12", "abcde"]);
  // A 3-character value is masked wherever it stands.
  const three = observe(all, page("t", "a", ["see k7q now"]));
  assert.ok("delivery" in three && !seen([three]).includes("k7q"));
  // 4: ab1 then b12.
  assert.ok("delivery" in observe(all, page("t", "a", ["ab1 weather"])));
  assert.equal((observe(all, page("t", "b", ["news b12"])) as { kind?: string }).kind, "refused");
  // 5: abc then cde, with unrelated text and another tab between.
  assert.ok("delivery" in observe(all, page("t", "a", ["abc"])));
  assert.ok("delivery" in observe(all, page("t", "b", ["unrelated paragraph"])));
  assert.equal((observe(all, page("t", "a", ["cde"])) as { kind?: string }).kind, "refused");
});
