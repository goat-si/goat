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

test("BD-216: short/low-entropy/non-HttpOnly UI preference cookies (MDN & Amazon) and select labels never false-trigger redaction_refused", () => {
  const all = sessions();
  // Typical public-site cookies from MDN & Amazon (short, low-entropy, or non-HttpOnly UI/preference/analytics)
  assert.equal(
    all.remember(
      "t",
      ["on", "off", "true", "false", "yes", "no"],
      [
        { name: "theme", value: "light", httpOnly: false },
        { name: "color_scheme", value: "dark", httpOnly: false },
        { name: "mdn_theme", value: "os-default", httpOnly: false },
        { name: "preferredlocale", value: "en-US" },
        { name: "i18n-prefs", value: "USD" },
        { name: "lc-main", value: "en_US" },
        { name: "skin", value: "noskin" },
        { name: "sp-cdn", value: "L5Z9:KR" },
        { name: "timezone", value: "America/Los_Angeles", httpOnly: false },
        { name: "ui_prefs", value: "theme=dark&lang=en-US&currency=USD", httpOnly: false },
        { name: "OptanonConsent", value: "isGpcEnabled=0&datestamp=Sun+Dec+06+2026&version=6.33.0", httpOnly: false },
        { name: "_ga", value: "GA1.1.123456789.1700000000", httpOnly: false },
        { name: "custom_mode", value: "default-light-theme", httpOnly: false },
      ],
      { selectLabels: ["United States", "Relevance", "English"] },
    ),
    true,
  );

  // Public MDN Fetch API page & Amazon mechanical keyboard search page must NEVER refuse.
  const mdn = observe(
    all,
    page("t", "mdn", [
      "Fetch API - Web APIs | MDN",
      "Switch between Light and Dark theme or os-default in en-us",
      "America Los_Angeles default light theme true false yes no",
    ]),
  );
  assert.ok("delivery" in mdn, JSON.stringify(mdn));

  const amazon = observe(
    all,
    page("t", "amz", [
      "Mechanical Keyboard - 89.99 usd - Sort by Relevance",
      "Shipping to United States in English, noskin layout",
    ]),
  );
  assert.ok("delivery" in amazon, JSON.stringify(amazon));
});

test("BD-216: real high-entropy session cookies & HttpOnly/CSRF tokens remain strictly fail-closed in coverage", () => {
  // 1) HttpOnly high-entropy session cookie
  const s1 = sessions();
  const sessToken = "9f8e7d6c5b4a3210fedcba9876543210";
  assert.equal(s1.remember("t", [], [{ name: "session_id", value: sessToken, httpOnly: true }]), true);
  assert.ok("delivery" in observe(s1, page("t", "a", [sessToken.slice(0, 16) + " unrelated trailing words"])));
  assert.equal((observe(s1, page("t", "b", [sessToken.slice(16) + " trailing"])) as { reason?: string }).reason, "redaction_refused");

  // 2) Unspecified httpOnly (like Network.getCookies { name, value }) high-entropy session cookie
  const s2 = sessions();
  const sidToken = "s3ssionCookieValue42";
  assert.equal(s2.remember("t", [], [{ name: "sid", value: sidToken }]), true);
  assert.ok("delivery" in observe(s2, page("t", "a", [sidToken.slice(0, 10) + " unrelated trailing words"])));
  assert.equal((observe(s2, page("t", "b", [sidToken.slice(10) + " trailing"])) as { reason?: string }).reason, "redaction_refused");

  // 3) Non-HttpOnly CSRF token (credential-named, high entropy)
  const s3 = sessions();
  const csrfToken = "a8f9b2c3d4e5f6a7b8c9d0e1";
  assert.equal(s3.remember("t", [], [{ name: "csrftoken", value: csrfToken, httpOnly: false }]), true);
  assert.ok("delivery" in observe(s3, page("t", "a", [csrfToken.slice(0, 12) + " unrelated trailing words"])));
  assert.equal((observe(s3, page("t", "b", [csrfToken.slice(12) + " trailing"])) as { reason?: string }).reason, "redaction_refused");

  // 4) Filled secret cookie (even short) stays strictly fail-closed
  const s4 = sessions();
  assert.equal(s4.remember("t", [], [{ name: "otp", value: "481516", filled: true }]), true);
  assert.ok("delivery" in observe(s4, page("t", "a", ["481 trailing"])));
  assert.equal((observe(s4, page("t", "b", ["516 trailing"])) as { reason?: string }).reason, "redaction_refused");
});

test("BD-216 C-GATE R1: selectLabels cannot poison session.values against later real secret coverage", () => {
  const all = sessions();
  assert.equal(all.remember("t", [], [], { selectLabels: ["MySecret42!"] }), true);
  // Same string later arrives as a real sensitive field value -> MUST enroll in session.coverage!
  assert.equal(all.remember("t", ["MySecret42!"]), true);
  assert.ok("delivery" in observe(all, page("t", "a", ["MySec trailing"])));
  assert.equal((observe(all, page("t", "b", ["ret42! trailing"])) as { reason?: string }).reason, "redaction_refused");

  // Also fails closed when history is incomplete before the upgrade.
  const bounded = createDeliverySessions({
    redactText,
    replacement: REDACTION_REPLACEMENT,
    limits: { ...DEFAULT_DELIVERY_LIMITS, maxHistoryTokens: 2 },
  });
  assert.equal(bounded.remember("t", [], [], { selectLabels: ["LateSecret99!"] }), true);
  assert.ok("delivery" in observe(bounded, page("t", "a", ["alpha bravo charlie delta"])));
  assert.equal(bounded.remember("t", ["LateSecret99!"]), false);
  assert.equal((bounded.masking("t") as { reason?: string }).reason, "redaction_history_lost");
});

test("BD-216 C-GATE R1: non-filled / non-HttpOnly cookie cannot block later filled or HttpOnly upgrade", () => {
  // 1) Short non-filled cookie observed first, later upgraded to filled: true -> upgrades masking + enrolls coverage!
  const s1 = sessions();
  assert.equal(s1.remember("t", [], [{ name: "otp", value: "481516" }]), true);
  assert.equal(s1.remember("t", [], [{ name: "otp", value: "481516", filled: true }]), true);
  // Filled substring masking works too (even embedded inside another word).
  const embedded = observe(s1, page("t", "a", ["prefix481516suffix"]));
  assert.ok("delivery" in embedded && !seen([embedded]).includes("481516"), JSON.stringify(embedded));
  // Cross-call coverage refusal holds.
  assert.ok("delivery" in observe(s1, page("t", "a", ["481 trailing"])));
  assert.equal((observe(s1, page("t", "b", ["516 trailing"])) as { reason?: string }).reason, "redaction_refused");

  // 2) Non-HttpOnly cookie observed first, later upgraded to httpOnly: true -> enrolls coverage!
  const s2 = sessions();
  const numericSess = "100200300400";
  assert.equal(s2.remember("t", [], [{ name: "session_id", value: numericSess, httpOnly: false }]), true);
  assert.equal(s2.remember("t", [], [{ name: "session_id", value: numericSess, httpOnly: true }]), true);
  assert.ok("delivery" in observe(s2, page("t", "a", ["100200 trailing"])));
  assert.equal((observe(s2, page("t", "b", ["300400 trailing"])) as { reason?: string }).reason, "redaction_refused");
});

test("BD-216 C-GATE R1: HttpOnly cookies >= 12 chars stay strictly fail-closed even with numeric/limited alphabet", () => {
  const all = sessions();
  const numericHttpOnly = "100200300400"; // 12 chars, only 5 unique digits
  assert.equal(all.remember("t", [], [{ name: "session_id", value: numericHttpOnly, httpOnly: true }]), true);
  assert.ok("delivery" in observe(all, page("t", "a", ["100200 trailing"])));
  assert.equal((observe(all, page("t", "b", ["300400 trailing"])) as { reason?: string }).reason, "redaction_refused");
});

test("BD-216-R1: saucedemo pre-delivered coverage poisoning does not poison thread while split-leak zebra42/horse stays blocked", () => {
  // 1) Saucedemo scenario: login page displays "standard_user" before login, then sets non-HttpOnly session-username=standard_user.
  const sauce = sessions();
  assert.ok("delivery" in observe(sauce, page("t", "login", ["Accepted usernames are: standard_user"])));
  assert.equal(
    sauce.remember("t", [], [{ name: "session-username", value: "standard_user", httpOnly: false }]),
    true,
  );
  const afterLogin = observe(sauce, page("t", "inv", ["Products for user with standard shipping"]));
  assert.ok("delivery" in afterLogin, JSON.stringify(afterLogin));

  // 2) Even for a real enrolled secret whose fragments were already 100% delivered BEFORE remember(),
  // later deliveries mentioning its fragments must NOT permanently poison the thread, while the full literal
  // value is STILL globally masked via maskDynamic.
  const preCovered = sessions();
  assert.ok("delivery" in observe(preCovered, page("t", "p1", ["alpha beta gamma"])));
  assert.equal(preCovered.remember("t", ["alpha_beta"]), true);
  const laterInnocent = observe(preCovered, page("t", "p2", ["alpha report and beta summary"]));
  assert.ok("delivery" in laterInnocent, JSON.stringify(laterInnocent));
  const laterLiteral = observe(preCovered, page("t", "p3", ["echo alpha_beta here"]));
  assert.ok("delivery" in laterLiteral, JSON.stringify(laterLiteral));
  assert.ok(!seen([laterLiteral]).includes("alpha_beta"), "literal value must still be masked globally");

  // 3) HttpOnly session-username (>=12 chars) stays unconditionally tracked in coverage.
  const httpOnlySession = sessions();
  assert.equal(
    httpOnlySession.remember("t", [], [{ name: "session-username", value: "standard_user", httpOnly: true }]),
    true,
  );
  assert.ok("delivery" in observe(httpOnlySession, page("t", "h1", ["standard trailing"])));
  assert.equal(
    (observe(httpOnlySession, page("t", "h2", ["_user trailing"])) as { reason?: string }).reason,
    "redaction_refused",
  );

  // 4) Real split-leak zebra42 + horse remains strictly refused!
  const splitLeak = sessions();
  assert.equal(splitLeak.remember("t", ["zebra42horse"]), true);
  assert.ok("delivery" in observe(splitLeak, page("t", "s1", ["spotted zebra42 in savannah"])));
  assert.equal(
    (observe(splitLeak, page("t", "s2", ["next to a horse today"])) as { reason?: string }).reason,
    "redaction_refused",
  );
});

test("Booking B0: trailing &token=abc followed by 200+ slots produces zero false [REDACTED] blanks", () => {
  const all = sessions();
  const manyTexts = [
    "https://www.booking.com/searchresults.html?aid=12345&token=abc123secret",
    ...Array.from({ length: 220 }, (_, i) => `HotelOption${i} Check-in`),
  ];
  const out = observe(all, page("t", "booking", manyTexts));
  assert.ok("delivery" in out, JSON.stringify(out));
  assert.equal(out.elements[0]?.text, "https://www.booking.com/searchresults.html?aid=12345&token=[REDACTED]");
  const falselyBlanked = out.elements.slice(1).filter((el) => el.text === REDACTION_REPLACEMENT);
  assert.equal(falselyBlanked.length, 0, `expected 0 falsely blanked slots, got ${falselyBlanked.length}`);
  assert.equal(out.elements[1]?.text, "HotelOption0 Check-in");
  assert.equal(out.elements[220]?.text, "HotelOption219 Check-in");
});

test("B1: disjoint split secrets in a 200-slot observation redact only their own slots and spare innocent middle slots", () => {
  const all = sessions();
  assert.equal(all.remember("t", ["Mx3Kd9Lp", "Qz8Wn4Tr"]), true);
  const texts = [
    "Header",
    "Mx",
    "3Kd9Lp",
    ...Array.from({ length: 195 }, (_, i) => `InnocentSlot_${i}`),
    "Qz",
    "8Wn4Tr",
    "Footer",
  ];
  const out = observe(all, page("t", "multi", texts));
  assert.ok("delivery" in out, JSON.stringify(out));
  assert.ok(!seen([out]).includes("Mx3Kd9Lp"));
  assert.ok(!seen([out]).includes("Qz8Wn4Tr"));
  assert.equal(out.elements[0]?.text, "Header");
  assert.equal(out.elements[1]?.text, REDACTION_REPLACEMENT);
  assert.equal(out.elements[2]?.text, REDACTION_REPLACEMENT);
  const middle = out.elements.slice(3, 198);
  assert.equal(middle.filter((el) => el.text === REDACTION_REPLACEMENT).length, 0, "innocent middle slots must not be wiped");
  assert.equal(out.elements[198]?.text, REDACTION_REPLACEMENT);
  assert.equal(out.elements[199]?.text, REDACTION_REPLACEMENT);
  assert.equal(out.elements[200]?.text, "Footer");
});

test("BD-216-R2: trailing &token=[REDACTED] at the 4096-char tail boundary never cascades into the next delivery", () => {
  const all = sessions();
  const d1 = observe(all, page("t", "a", ["https://www.booking.com/search?aid=1&token=secret999"]));
  assert.ok("delivery" in d1, JSON.stringify(d1));
  assert.equal(d1.elements[0]?.text, "https://www.booking.com/search?aid=1&token=[REDACTED]");

  // Next delivery starts immediately with non-whitespace title & elements: must NOT cascade across the tail!
  const d2 = observe(all, {
    ...page("t", "a", ["Check-in", "SeoulHotels", "PriceSummary"]),
    title: "BookingSearch",
  });
  assert.ok("delivery" in d2, JSON.stringify(d2));
  assert.equal(d2.title, "BookingSearch");
  assert.equal(d2.elements[0]?.text, "Check-in");
  assert.equal(d2.elements[1]?.text, "SeoulHotels");
  assert.equal(d2.elements[2]?.text, "PriceSummary");
});
