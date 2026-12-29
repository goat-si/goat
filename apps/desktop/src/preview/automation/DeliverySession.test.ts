// Security core for DeliverySession: cross-call/cross-tab split-secret coverage, encoded/numeric OTP forms, strict mode, cap fail-closed, anti-poisoning.
import { strict as assert } from "node:assert";
import { randomBytes } from "node:crypto";
import { test } from "node:test";
import { redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import { createDeliverySessions, DEFAULT_DELIVERY_LIMITS, fragmentTokens } from "./DeliverySession.ts";
import { finalizeLogs, finalizeObservation, logsSlots, observationSlots, type ObservationDraft, type ObservationMasking } from "./Observation.ts";

const sessions = () => createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
const randomSecret = () => "Q" + randomBytes(6).toString("hex");
const tab = (threadId: string, tabId: string) => ({ threadId, tabId, generation: 1 });
let node = 100;
const page = (threadId: string, tabId: string, texts: ReadonlyArray<string>): ObservationDraft => ({
  ref: tab(threadId, tabId), surfaceGeneration: 1, url: "https://site.example/", title: "Site",
  frames: [{ frameId: "F0", parentFrameId: null }],
  elements: texts.map((text) => ({ frameId: "F0", backendNodeId: node++, parentBackendNodeId: 1, role: "text", text })),
});
const observe = (all: ReturnType<typeof sessions>, draft: ObservationDraft) => {
  const masking = all.masking(draft.ref.threadId);
  if ("kind" in masking) return masking;
  const observation = finalizeObservation(draft, masking as ObservationMasking);
  const delivery = all.admit(draft.ref.threadId, observationSlots(observation));
  return "kind" in delivery ? delivery : { ...observation, delivery };
};

test("split secrets across calls, tabs, logs, call boundaries, and short 3-5 char overlaps fail closed without recording refused fragments", () => {
  const all = sessions();
  const secret = randomSecret();
  all.remember("thread1", [secret]);
  assert.ok("delivery" in observe(all, page("thread1", "tabA", [secret.slice(0, 6), "unrelated"])));
  const crossTab = observe(all, page("thread1", "tabB", ["more", secret.slice(6)]));
  assert.equal((crossTab as { reason?: string }).reason, "redaction_refused");
  // Another thread is isolated.
  assert.ok("delivery" in observe(all, page("thread2", "tabC", [secret.slice(6)])));

  // Refused delivery records nothing; logs share the same session.
  const s2 = sessions();
  s2.remember("t", ["Hv5Rt8Ws"]);
  assert.ok("delivery" in observe(s2, page("t", "a", ["Hv5Rt"])));
  const logs = finalizeLogs({ ref: tab("t", "a"), entries: [{ seq: 1, timestamp: 1, kind: "console.log", text: "x 8Ws" }], dropped: 0, since: 0 }, s2.masking("t") as ObservationMasking);
  assert.equal((s2.admit("t", logsSlots(logs)) as { kind?: string }).kind, "refused");

  // Tail boundary < 3 chars and 4/5-char overlaps.
  const s3 = sessions();
  s3.remember("t", ["Mx3Kd9Lp", "ab12", "abcde"]);
  assert.ok("delivery" in observe(s3, page("t", "a", ["see Mx"])));
  const tail = observe(s3, { ...page("t", "a", ["ok"]), title: "3Kd9Lp" });
  assert.ok("delivery" in tail && tail.title === REDACTION_REPLACEMENT);
  assert.ok("delivery" in observe(s3, page("t", "a", ["ab1 weather"])));
  assert.equal((observe(s3, page("t", "b", ["news b12"])) as { kind?: string }).kind, "refused");
  assert.ok("delivery" in observe(s3, page("t", "a", ["abc"])));
  assert.equal((observe(s3, page("t", "b", ["cde"])) as { kind?: string }).kind, "refused");
});

test("URL-encoded fragments, hex/separator numeric OTPs, prefix projection, and late-learned secrets cannot complete", () => {
  const s1 = sessions();
  s1.remember("t", ["zebra/42!fox", "481516"]);
  assert.ok("delivery" in observe(s1, page("t", "a", ["q=zebra%2f42"])));
  assert.equal((observe(s1, page("t", "a", ["then %21fox"])) as { kind?: string }).kind, "refused");
  assert.equal((observe(s1, page("t", "a", ["code 0x758ec"])) as { kind?: string }).kind, "refused");
  assert.ok(fragmentTokens("4.81516e5").includes("481516"));

  const s2 = sessions();
  const prefix = observe(s2, page("t", "a", ["token ghp_ABCDEFGHIJ end"]));
  assert.ok("delivery" in prefix && !JSON.stringify(prefix).includes("ghp_ABCDEFGHIJ"));

  const s3 = sessions();
  assert.ok("delivery" in observe(s3, page("t", "a", ["abcdef"])));
  s3.remember("t", ["abcdef123456"]);
  assert.equal((observe(s3, page("t", "a", ["123456"])) as { kind?: string }).kind, "refused");
});

test("caps, oversized values, full history, and strict mode fail closed; long values mask whole", () => {
  const small = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT, limits: { ...DEFAULT_DELIVERY_LIMITS, maxRecipients: 1, maxValues: 2 } });
  assert.equal(small.remember("t", ["aaaaaa1", "bbbbbb2"]), true);
  assert.equal(small.remember("t", ["cccccc3"]), false);
  assert.equal((small.masking("t") as { reason?: string }).reason, "redaction_history_lost");

  const sSize = sessions();
  assert.equal(sSize.remember("t", ["x".repeat(DEFAULT_DELIVERY_LIMITS.maxValueChars + 1)]), false);
  assert.equal((sSize.masking("t") as { reason?: string }).reason, "redaction_history_lost");

  const sLong = sessions();
  const long = Array.from({ length: 600 }, (_, i) => "Kq" + (i % 97).toString(36) + "Zx9w").join("").slice(0, 6000);
  assert.equal(sLong.remember("t", [long]), true);
  const outLong = observe(sLong, { ...page("t", "a", ["body"]), title: long });
  assert.ok("delivery" in outLong && !outLong.title.includes(long.slice(0, 64)));

  const sStrict = sessions();
  const strictOut = finalizeObservation(
    {
      ...page("t", "a", ["Visible"]),
      elements: [
        { frameId: "F0", backendNodeId: 1, parentBackendNodeId: null, role: "text", text: "Visible" },
        { frameId: "F0", backendNodeId: 2, parentBackendNodeId: null, role: "textbox", name: "Note", text: "typed", field: { kind: "contenteditable", filled: true } },
      ],
    },
    sStrict.masking("t") as ObservationMasking,
    undefined,
    { strict: true },
  );
  assert.equal(strictOut.elements[1]?.omitted, "strict");
  assert.equal(strictOut.elements[1]?.text, undefined);
});

test("BD-216 C-GATE: HttpOnly cookies stay fail-closed and selectLabels/non-HttpOnly cannot poison real secret coverage", () => {
  const s = sessions();
  assert.equal(s.remember("t", [], [], { selectLabels: ["MySecret42!"] }), true);
  assert.equal(s.remember("t", ["MySecret42!"]), true);
  assert.ok("delivery" in observe(s, page("t", "a", ["MySec trailing"])));
  assert.equal((observe(s, page("t", "b", ["ret42! trailing"])) as { reason?: string }).reason, "redaction_refused");

  const s2 = sessions();
  const numericSess = "100200300400";
  assert.equal(s2.remember("t", [], [{ name: "session_id", value: numericSess, httpOnly: false }]), true);
  assert.equal(s2.remember("t", [], [{ name: "session_id", value: numericSess, httpOnly: true }]), true);
  assert.ok("delivery" in observe(s2, page("t", "a", ["100200 trailing"])));
  assert.equal((observe(s2, page("t", "b", ["300400 trailing"])) as { reason?: string }).reason, "redaction_refused");
});
