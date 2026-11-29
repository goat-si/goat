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
  createTabSecretMemory,
  EFFECTING_CDP_METHODS,
  guardCdpPayload,
  type AgentTabRef,
  type AutomationEvent,
  type FieldLikeNode,
} from "./AutomationPort.ts";
import { dottedPattern, maskSecrets, protectedNumbers } from "./pageSecrets.ts";

const ref: AgentTabRef = { threadId: "t1", tabId: "tab1", generation: 3 };
const live: { threadId: string; generation: number; controller: "agent" | "human" | "none"; devtoolsOpen: boolean } = { threadId: "t1", generation: 3, controller: "agent", devtoolsOpen: false };

// What the implementation passes: DOM attributes -> P3-V isSensitiveField (AX nodes are resolved to their DOM node there).
const attrsOf = (node: FieldLikeNode): Record<string, string> => {
  const list = Array.isArray(node["attributes"]) ? (node["attributes"] as string[]) : [];
  const out: Record<string, string> = {};
  for (let i = 0; i + 1 < list.length; i += 2) out[list[i] as string] = list[i + 1] as string;
  return out;
};
// The tab's known secrets: a password with no pattern, a one-time code with a leading zero, a 3-digit PIN, a session cookie.
const PAGE_FIELD_VALUES = ["hunter2", "481516", "012345", "123"];
const PAGE_COOKIES = [{ name: "sid", value: "s3ssionCookieValue42" }];
const rules = (axSensitive: ReadonlySet<number> = new Set(), known: ReadonlyArray<string> = PAGE_FIELD_VALUES) => ({
  maskDynamic: maskSecrets(dottedPattern(known), PAGE_COOKIES),
  protectedNumbers: protectedNumbers(known),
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


test("P1-1: a protected number in a typed value (console arg, AX value) or a digit run is masked, leading zeros too", () => {
  const payload = {
    method: "Runtime.consoleAPICalled",
    params: { args: [{ type: "number", value: 481516 }, { type: "number", value: 12345, description: "12345" }, { type: "string", value: "code 12345 sent" }] },
  };
  const out = guardCdpPayload(payload, rules());
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!text.includes("481516") && !text.includes("12345"), text);
  // Protocol numbers outside a typed value object stay (node ids, timestamps).
  const meta = guardCdpPayload({ nodeId: 481516, timestamp: 12345 }, rules());
  assert.ok(meta.ok && JSON.stringify(meta.payload).includes("481516"));
});

test("P1-2: an image or video data URL anywhere in a string refuses the payload", () => {
  for (const value of ["thumbnail=data:image/png;base64,AAAA", "background:url(data:image/jpeg;base64,AAAA)", "x DATA:VIDEO/webm;base64,AA"]) {
    const out = guardCdpPayload({ style: value }, rules());
    assert.ok(!out.ok && out.refusal.reason === "pixel_readback", value);
  }
});

test("P1-3: a short known value is masked inside other text", () => {
  const out = guardCdpPayload({ text: "prefix123suffix" }, rules());
  assert.ok(out.ok && !JSON.stringify(out.payload).includes("123"), JSON.stringify(out.ok && out.payload));
});

test("P1-4: a sensitive TEXTAREA or AX node keeps only protocol metadata; text children and old values go", () => {
  const doc = {
    root: {
      nodeName: "BODY",
      children: [
        {
          nodeId: 5,
          nodeName: "TEXTAREA",
          attributes: ["name", "api_key", "value", "old"],
          children: [{ nodeId: 6, nodeName: "#text", nodeValue: "previous-secret-not-current" }],
          name: "previous-secret-not-current",
        },
      ],
    },
  };
  const out = guardCdpPayload(doc, rules());
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!text.includes("previous-secret-not-current") && !text.includes('"old"'), text);
  assert.ok(text.includes('"nodeId":5') && text.includes("TEXTAREA"), text);
  const ax = { nodes: [{ backendDOMNodeId: 9, nodeId: "9", role: { type: "role", value: "textbox" }, name: { type: "computedString", value: "earlier: zebra42" }, properties: [{ name: "x", value: { type: "string", value: "zebra42" } }] }] };
  const axOut = guardCdpPayload(ax, rules(new Set([9])));
  assert.ok(axOut.ok && !JSON.stringify(axOut.payload).includes("zebra42"), JSON.stringify(axOut.ok && axOut.payload));
});

test("P1-5: the tab's secret memory masks an earlier value after the field changed, and forgets nothing until cleared", () => {
  const memory = createTabSecretMemory(3);
  memory.add("first-pass");
  memory.add("filled-secret");
  memory.add("cookie-before-rotation");
  // The field now holds a new value; the earlier one echoes in the console.
  memory.add("second-pass");
  const out = guardCdpPayload({ log: "was filled-secret and second-pass" }, rules(new Set(), memory.values()));
  assert.ok(out.ok && !/filled-secret|second-pass/.test(JSON.stringify(out.payload)), JSON.stringify(out.ok && out.payload));
  assert.equal(memory.size, 3);
  memory.clear();
  assert.equal(memory.size, 0);
});

test("P1-6: effecting lease methods need a requestId; reads do not", () => {
  for (const method of EFFECTING_CDP_METHODS) assert.ok(CDP_ALLOWED_METHODS.has(method), method);
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "Input.dispatchMouseEvent" })?.reason, "request_id_required");
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "Input.dispatchMouseEvent", requestId: "r9" }), null);
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "Page.reload" })?.reason, "request_id_required");
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "DOM.getDocument" }), null);
});
