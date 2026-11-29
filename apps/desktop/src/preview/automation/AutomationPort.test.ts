// Contract tests for the P3-B automation port rules (AutomationPort.ts), with P3-V's real ruleset.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { isSensitiveField, redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import {
  AUTOMATION_PORT_VERSION,
  CDP_ALLOWED_EVENTS,
  CDP_ALLOWED_METHODS,
  checkLeaseCall,
  createBoundedQueue,
  createReceiptLedger,
  guardCdpPayload,
  type AgentTabRef,
  type AutomationEvent,
  type FieldLikeNode,
} from "./AutomationPort.ts";
import { dottedPattern, maskSecrets } from "./pageSecrets.ts";

const ref: AgentTabRef = { threadId: "t1", tabId: "tab1", generation: 3 };
const live: { threadId: string; generation: number; controller: "agent" | "human" | "none"; devtoolsOpen: boolean } = { threadId: "t1", generation: 3, controller: "agent", devtoolsOpen: false };

// What the implementation passes: DOM attributes -> P3-V isSensitiveField (AX nodes are resolved to their DOM node there).
const attrsOf = (node: FieldLikeNode): Record<string, string> => {
  const list = Array.isArray(node["attributes"]) ? (node["attributes"] as string[]) : [];
  const out: Record<string, string> = {};
  for (let i = 0; i + 1 < list.length; i += 2) out[list[i] as string] = list[i + 1] as string;
  return out;
};
// The page's current secrets: a password with no pattern, a one-time code, a session cookie.
const PAGE_FIELD_VALUES = ["hunter2", "481516"];
const PAGE_COOKIES = [{ name: "sid", value: "s3ssionCookieValue42" }];
const rules = (axSensitive: ReadonlySet<number> = new Set()) => ({
  maskDynamic: maskSecrets(dottedPattern(PAGE_FIELD_VALUES), PAGE_COOKIES),
  redactText,
  replacement: REDACTION_REPLACEMENT,
  isSensitiveNode: (node: FieldLikeNode) =>
    typeof node["backendDOMNodeId"] === "number" && !Array.isArray(node["attributes"])
      ? axSensitive.has(node["backendDOMNodeId"] as number)
      : isSensitiveField(attrsOf(node)),
});

test("version 1", () => assert.equal(AUTOMATION_PORT_VERSION, 1));

test("no pixel, screencast, PDF or evaluate method is on a lease", () => {
  for (const method of [
    "Page.captureScreenshot",
    "Page.startScreencast",
    "Page.screencastFrameAck",
    "Page.printToPDF",
    "Page.captureSnapshot",
    "Runtime.evaluate",
    "Runtime.callFunctionOn",
    "Debugger.enable",
    "Target.attachToTarget",
  ])
    assert.equal(CDP_ALLOWED_METHODS.has(method), false, method);
  assert.equal(CDP_ALLOWED_EVENTS.has("Page.screencastFrame"), false);
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "Page.captureScreenshot" })?.reason, "method_not_allowed");
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "DOM.getDocument" }), null);
});

test("every call re-checks tab, thread, generation, devtools, lease and controller", () => {
  const reason = (over: Partial<typeof live> | null, leaseLive = true) =>
    checkLeaseCall({ ref, current: over === null ? null : { ...live, ...over }, leaseLive })?.reason ?? null;
  assert.equal(reason(null), "tab_closed");
  assert.equal(reason({ threadId: "t2" }), "not_owner");
  assert.equal(reason({ generation: 4 }), "stale_generation");
  assert.equal(reason({ devtoolsOpen: true }), "devtools_open");
  assert.equal(reason({}, false), "lease_lost");
  assert.equal(reason({ controller: "human" }), "user_in_control");
  assert.equal(reason({}), null);
  const refused = checkLeaseCall({ ref, current: null, leaseLive: true });
  assert.equal(refused?.nothingSent, true);
});

test("strings are redacted with the P3-V ruleset", () => {
  const out = guardCdpPayload({ text: "Authorization: Bearer abcdefghijklmnop0123" }, rules());
  assert.equal(out.ok, true);
  assert.ok(out.ok && !JSON.stringify(out.payload).includes("abcdefghijklmnop0123"));
});

test("image or video data URLs refuse the payload as pixel readback", () => {
  for (const url of ["data:image/png;base64,AAAA", " DATA:video/webm;base64,AAAA"]) {
    const out = guardCdpPayload({ result: { value: url } }, rules());
    assert.equal(out.ok, false);
    assert.ok(!out.ok && out.refusal.reason === "pixel_readback");
  }
});

test("a sensitive DOM field's value attribute is replaced, a plain field is kept", () => {
  const doc = {
    root: {
      nodeName: "BODY",
      children: [
        { nodeName: "INPUT", attributes: ["type", "password", "value", "hunter2"] },
        { nodeName: "INPUT", attributes: ["name", "otp", "value", "123456"] },
        { nodeName: "INPUT", attributes: ["name", "city", "value", "Seoul"] },
      ],
    },
  };
  const out = guardCdpPayload(doc, rules());
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!text.includes("hunter2") && !text.includes("123456"), text);
  assert.ok(text.includes("Seoul"), text);
});

test("an AX node the implementation marks sensitive has its value replaced", () => {
  const ax = { nodes: [{ backendDOMNodeId: 7, role: { value: "textbox" }, value: { type: "string", value: "opensesame" } }] };
  const out = guardCdpPayload(ax, rules(new Set([7])));
  assert.ok(out.ok && !JSON.stringify(out.payload).includes("opensesame"));
  const kept = guardCdpPayload(ax, rules());
  assert.ok(kept.ok && JSON.stringify(kept.payload).includes("opensesame"));
});

test("a field's current value copied into console, DOM text or an exception is masked (no pattern needed)", () => {
  const payloads = [
    { method: "Runtime.consoleAPICalled", params: { type: "log", args: [{ type: "string", value: "pw is hunter2" }] } },
    { root: { nodeName: "P", children: [{ nodeName: "#text", nodeValue: "Your code: 481516." }] } },
    { exceptionDetails: { text: "Uncaught", exception: { description: "Error: bad token s3ssionCookieValue42" } } },
  ];
  for (const payload of payloads) {
    const out = guardCdpPayload(payload, rules());
    assert.ok(out.ok);
    const text = JSON.stringify(out.ok && out.payload);
    for (const secret of ["hunter2", "481516", "s3ssionCookieValue42"]) assert.ok(!text.includes(secret), text);
  }
  // v1 masks a long secret even inside a longer word (over-masking, never a leak); ordinary text stays.
  const plain = guardCdpPayload({ text: "an ordinary sentence with 2026 in it" }, rules());
  assert.ok(plain.ok && JSON.stringify(plain.payload).includes("an ordinary sentence with 2026 in it"));
  const inside = guardCdpPayload({ text: "hunter22" }, rules());
  assert.ok(inside.ok && !JSON.stringify(inside.payload).includes("hunter2"));
});

test("a full queue delivers one overflow notice and ends the subscription", () => {
  const delivered: AutomationEvent[] = [];
  let ended = 0;
  const queue = createBoundedQueue(2, (event) => delivered.push(event), () => (ended += 1));
  const overflow: AutomationEvent = { kind: "overflow", dropped: 0 };
  queue.push(overflow);
  queue.push(overflow);
  queue.push(overflow);
  queue.push(overflow);
  queue.drain();
  assert.deepEqual(delivered, [{ kind: "overflow", dropped: 1 }]);
  assert.equal(ended, 1);
  assert.equal(queue.ended, true);
});

test("the receipt ledger answers again after a lost channel; an evicted or unseen request is unknown, never nothing-sent", () => {
  const ledger = createReceiptLedger(2);
  assert.deepEqual(ledger.get("r0"), { kind: "unknown", requestId: "r0", reason: "not_in_ledger" });
  ledger.record("r1", { kind: "dispatched", requestId: "r1", ref, at: 1 });
  ledger.record("r2", { kind: "unknown", requestId: "r2", ref, at: 2, reason: "lost_channel" });
  ledger.record("r3", { kind: "dispatched", requestId: "r3", ref, at: 3 });
  // r1 was dispatched, then evicted: after a lost channel it must not look retryable.
  const evicted = ledger.get("r1");
  assert.equal(evicted.kind, "unknown");
  assert.notEqual(evicted.kind, "refused");
  assert.equal(ledger.get("r2")?.kind, "unknown");
  assert.equal(ledger.get("r3")?.kind, "dispatched");
});

test("an openAgentTab request replays its tab while the tab lives, and not after it closed", () => {
  const ledger = createReceiptLedger(1);
  ledger.rememberOpen("open-1", ref);
  for (let i = 0; i < 5; i++) ledger.record(`other-${i}`, { kind: "dispatched", requestId: `other-${i}`, ref, at: i });
  assert.deepEqual(ledger.openFor("open-1"), ref);
  ledger.forgetTab(ref.tabId);
  assert.equal(ledger.openFor("open-1"), null);
});


test("a sensitive node's object value keeps no raw sibling or nested field (P3-S probe on c7bf24b)", () => {
  const ax = {
    nodes: [
      {
        backendDOMNodeId: 9,
        value: {
          type: "string",
          value: "opensesame",
          description: "copied hunter2 here",
          nested: { note: "Authorization: Bearer abcdefghijklmnop0123", deeper: ["s3ssionCookieValue42"] },
        },
        nodeValue: { value: "x", sibling: "otp 481516" },
      },
    ],
  };
  const out = guardCdpPayload(ax, rules(new Set([9])));
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  for (const secret of ["opensesame", "hunter2", "abcdefghijklmnop0123", "s3ssionCookieValue42", "481516"])
    assert.ok(!text.includes(secret), secret + " in " + text);
});

