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
  REQUEST_ID_PATTERN,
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
  secretMemoryFull: false,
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
  const ax = { nodes: [{ nodeId: "7", backendDOMNodeId: 7, role: { value: "textbox" }, value: { type: "string", value: "opensesame" } }] };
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

test("P1-6: effecting lease methods need a requestId; reads do not", () => {
  for (const method of EFFECTING_CDP_METHODS) assert.ok(CDP_ALLOWED_METHODS.has(method), method);
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "Input.dispatchMouseEvent" })?.reason, "request_id_required");
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "Input.dispatchMouseEvent", requestId: "r9" }), null);
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "Page.reload" })?.reason, "request_id_required");
  assert.equal(checkLeaseCall({ ref, current: live, leaseLive: true, method: "DOM.getDocument" }), null);
});

const dispatched = (requestId: string) => ({ kind: "dispatched" as const, requestId, ref, at: 1 });

test("ledger: an unseen id is unknown/not_in_ledger, never nothing-sent; a reserved id answers lost_channel until settled", () => {
  const ledger = createReceiptLedger(4);
  assert.deepEqual(ledger.get("c:1"), { kind: "unknown", requestId: "c:1", reason: "not_in_ledger" });
  assert.deepEqual(ledger.reserve("c:1", "click#1"), { kind: "new" });
  assert.equal(ledger.get("c:1").kind, "unknown");
  ledger.settle("c:1", dispatched("c:1"));
  assert.equal(ledger.get("c:1").kind, "dispatched");
});

test("ledger round 2 P1-6: reservation is atomic, ids bind to their operation, receipts are monotonic", () => {
  const ledger = createReceiptLedger(4);
  assert.equal(ledger.reserve("c:1", "click#1").kind, "new");
  // A second reserve of the same id while in flight never dispatches.
  const again = ledger.reserve("c:1", "click#1");
  assert.ok(again.kind === "replay" && again.receipt.kind === "unknown");
  const other = ledger.reserve("c:1", "type#2");
  assert.ok(other.kind === "refused" && other.receipt.reason === "request_id_reused");
  ledger.settle("c:1", dispatched("c:1"));
  // A late refusal cannot overwrite the dispatched receipt.
  const late = ledger.settle("c:1", { kind: "refused", reason: "lease_lost", nothingSent: true, message: "late" });
  assert.equal(late.kind, "dispatched");
  assert.equal(ledger.get("c:1").kind, "dispatched");
  const replay = ledger.reserve("c:1", "click#1");
  assert.ok(replay.kind === "replay" && replay.receipt.kind === "dispatched");
  const bad = ledger.reserve("no-seq", "x");
  assert.ok(bad.kind === "refused" && bad.receipt.reason === "request_id_required");
  assert.ok(REQUEST_ID_PATTERN.test("host7:42") && !REQUEST_ID_PATTERN.test("host7"));
});

test("ledger round 2 P1-6: an evicted id never dispatches again, even after a lost channel", () => {
  const ledger = createReceiptLedger(2);
  for (const seq of [1, 2, 3, 4]) {
    assert.equal(ledger.reserve(`c:${seq}`, `op${seq}`).kind, "new");
    ledger.settle(`c:${seq}`, dispatched(`c:${seq}`));
  }
  // c:1 and c:2 were dispatched and evicted: a retry after a lost channel must not dispatch.
  for (const seq of [1, 2]) {
    const retry = ledger.reserve(`c:${seq}`, `op${seq}`);
    assert.ok(retry.kind === "replay" && retry.receipt.kind === "unknown", JSON.stringify(retry));
  }
  // Another client's ids are unaffected; a new seq dispatches.
  assert.equal(ledger.reserve("d:1", "op").kind, "new");
  assert.equal(ledger.reserve("c:5", "op5").kind, "new");
  // In-flight reservations are never evicted.
  for (const seq of [6, 7, 8]) { ledger.reserve(`c:${seq}`, "x"); ledger.settle(`c:${seq}`, dispatched(`c:${seq}`)); }
  assert.equal(ledger.get("c:5").kind, "unknown");
  const stillFlying = ledger.reserve("c:5", "op5");
  assert.ok(stillFlying.kind === "replay" && stillFlying.receipt.kind === "unknown");
});

test("round 2 P1-1: secret memory never evicts; when full it says so (the port then refuses lease output)", () => {
  const memory = createTabSecretMemory(3);
  assert.equal(memory.add("first-secret"), true);
  memory.add("b-secret");
  memory.add("c-secret");
  assert.equal(memory.add("d-secret"), false);
  assert.equal(memory.full, true);
  // The first secret is still protected.
  assert.ok(memory.values().includes("first-secret"));
  const out = guardCdpPayload({ log: "echo first-secret" }, rules(new Set(), memory.values()));
  assert.ok(out.ok && !JSON.stringify(out.payload).includes("first-secret"));
  memory.clear();
  assert.equal(memory.size, 0);
  assert.equal(memory.full, false);
});

test("round 2 P1-2: a sensitive node keeps only allowlisted attributes by original name; contenteditable nodes are classified", () => {
  const node = { nodeId: 3, nodeName: "INPUT", attributes: ["type", "password", "value", "zebra-old", "title", "zebra-old", "data-history", "zebra-older", "name", "pw"] };
  const out = guardCdpPayload(node, rules());
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!text.includes("zebra-old") && !text.includes("zebra-older"), text);
  // Round 3 P1-3: name is page-controlled, so it is masked too; type=password is a validated token.
  assert.ok(text.includes('"password"') && !text.includes('"pw"'), text);
  // A known secret equal to an attribute name cannot rename "value" into something that escapes the check.
  const renamed = guardCdpPayload(node, rules(new Set(), ["value"]));
  assert.ok(renamed.ok && !JSON.stringify(renamed.payload).includes("zebra-old"));
  // A contenteditable DIV the implementation marks sensitive (CSS-masked) is classified too.
  const div = { nodeId: 4, nodeName: "DIV", attributes: ["contenteditable", "true", "style", "-webkit-text-security: disc"], children: [{ nodeId: 5, nodeName: "#text", nodeValue: "typed-zebra" }] };
  const divOut = guardCdpPayload(div, { ...rules(), isSensitiveNode: (n: FieldLikeNode) => n["nodeName"] === "DIV" });
  assert.ok(divOut.ok && !JSON.stringify(divOut.payload).includes("typed-zebra"), JSON.stringify(divOut.ok && divOut.payload));
});

test("round 2 P1-3: in a flat AX list a sensitive parent's separately listed descendants lose their text; unplaced nodes too", () => {
  const ax = {
    nodes: [
      { nodeId: "1", childIds: ["2"], role: { type: "role", value: "RootWebArea" }, name: { type: "computedString", value: "Login" } },
      { nodeId: "2", parentId: "1", backendDOMNodeId: 9, childIds: ["3"], role: { type: "role", value: "textbox" } },
      { nodeId: "3", parentId: "2", backendDOMNodeId: 10, childIds: [], role: { type: "role", value: "StaticText" }, name: { type: "computedString", value: "old-zebra-text" } },
      { nodeId: "7", parentId: "99", childIds: [], role: { type: "role", value: "StaticText" }, name: { type: "computedString", value: "orphan-zebra" } },
    ],
  };
  const out = guardCdpPayload(ax, rules(new Set([9])));
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!text.includes("old-zebra-text") && !text.includes("orphan-zebra"), text);
  assert.ok(text.includes("Login"), text);
});

test("round 2 P1-4: URL- and form-encoded secrets and complete numeric tokens are masked", () => {
  const known = ["zebra 42!", "1000000000000000000000"];
  const out = guardCdpPayload({ a: "q=zebra%2042!", b: "q=zebra+42%21", c: "big 1e+21 here", d: { type: "number", value: 1e21 } }, rules(new Set(), known));
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!text.includes("zebra%2042") && !text.includes("zebra+42") && !text.includes("1e+21") && !text.includes("1e21"), text);
});

test("round 2 P1-5: a lease call needs controller agent", () => {
  assert.equal(checkLeaseCall({ ref, current: { ...live, controller: "none" }, leaseLive: true, method: "DOM.getDocument" })?.reason, "not_in_control");
  assert.equal(checkLeaseCall({ ref, current: { ...live, controller: "none" }, leaseLive: true, method: "Input.dispatchMouseEvent", requestId: "c:1" })?.reason, "not_in_control");
});

test("round 3 P1-6: openAgentTab is bound to thread and URL, answers unknown while opening, replays its tab, survives eviction", () => {
  const ledger = createReceiptLedger(1);
  assert.equal(ledger.reserveOpen("c:1", "t1|https://a").kind, "new");
  const concurrent = ledger.reserveOpen("c:1", "t1|https://a");
  assert.ok(concurrent.kind === "unknown", JSON.stringify(concurrent));
  const changed = ledger.reserveOpen("c:1", "t1|https://evil");
  assert.ok(changed.kind === "refused" && changed.receipt.reason === "request_id_reused");
  ledger.settleOpen("c:1", ref);
  for (const seq of [2, 3, 4]) { ledger.reserve(`c:${seq}`, "x"); ledger.settle(`c:${seq}`, dispatched(`c:${seq}`)); }
  const replay = ledger.reserveOpen("c:1", "t1|https://a");
  assert.ok(replay.kind === "tab" && replay.ref.tabId === ref.tabId, JSON.stringify(replay));
  const reuseAfterEviction = ledger.reserveOpen("c:1", "t2|https://b");
  assert.ok(reuseAfterEviction.kind === "refused");
  ledger.forgetTab(ref.tabId);
  assert.equal(ledger.openFor("c:1"), null);
  // A spent id never opens a second tab after its tab closed.
  assert.notEqual(ledger.reserveOpen("c:1", "t1|https://a").kind, "new");
});

test("round 3 P1-1: a full secret memory refuses every payload, including the value it could not remember", () => {
  const memory = createTabSecretMemory(1);
  memory.add("kept-secret");
  assert.equal(memory.add("unremembered-zebra"), false);
  const out = guardCdpPayload({ log: "unremembered-zebra" }, { ...rules(new Set(), memory.values()), secretMemoryFull: memory.full });
  assert.ok(!out.ok && out.refusal.reason === "redaction_refused");
});

test("round 3 P1-2: AX list members are classified by membership; leaves with only parentId and unresolved ancestry fail closed", () => {
  const ax = {
    nodes: [
      { nodeId: "1", role: { type: "role", value: "RootWebArea" }, name: { type: "computedString", value: "Page" } },
      { nodeId: "2", parentId: "1", backendDOMNodeId: 9 },
      { nodeId: "3", parentId: "2", name: { type: "computedString", value: "leaf-zebra" } },
      { nodeId: "4", parentId: "88", backendDOMNodeId: 12, name: { type: "computedString", value: "orphan-with-backend" } },
    ],
  };
  const out = guardCdpPayload(ax, rules(new Set([9])));
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!text.includes("leaf-zebra") && !text.includes("orphan-with-backend"), text);
  assert.ok(text.includes("Page"), text);
  const twoRoots = guardCdpPayload({ nodes: [{ nodeId: "a", name: { type: "s", value: "root-a" } }, { nodeId: "b", name: { type: "s", value: "root-b" } }] }, rules());
  assert.ok(twoRoots.ok && !/root-a|root-b/.test(JSON.stringify(twoRoots.payload)));
});

test("round 3 P1-3: a sensitive node's name and id are masked; only validated protocol tokens stay", () => {
  const node = { nodeId: 3, nodeName: "INPUT", attributes: ["type", "password", "name", "old-zebra", "id", "old-zebra-2", "autocomplete", "current-password", "role", "zebra-role", "type", "zebra-type"] };
  const out = guardCdpPayload(node, rules(new Set(), []));
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!/old-zebra|zebra-role|zebra-type/.test(text), text);
  assert.ok(text.includes('"password"') && text.includes('"current-password"'), text);
});

test("round 3 P1-4: percent escapes in either case and the well-formed form of an unpaired surrogate are masked", () => {
  const known = ["zebra/42!", "ab\ud800cd"];
  const out = guardCdpPayload({ a: "q=zebra%2f42!", b: "q=zebra%2F42%21", c: "x ab\ufffdcd y", d: "q=ab%EF%BF%BDcd" }, rules(new Set(), known));
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!/zebra%2[fF]42/.test(text) && !text.includes("ab\ufffdcd") && !text.includes("ab%EF%BF%BDcd"), text);
});

test("round 3 P1-5: every numeric spelling of a protected number is masked", () => {
  const out = guardCdpPayload({ a: ".1e22 1.e+21 1e21 10e20 1000000000000000000000.0" }, rules(new Set(), ["1000000000000000000000"]));
  assert.ok(out.ok);
  const text = JSON.stringify(out.ok && out.payload);
  assert.ok(!/\.1e22|1\.e\+21|1e21|10e20|1000000000000000000000/.test(text), text);
});

test("P3-S prerequisite: a secret split across nodes or console args refuses the payload", () => {
  const split = [
    { a: "hun", b: "ter2" },
    { args: [{ type: "string", value: "4815" }, { type: "string", value: "16" }] },
    { root: { nodeName: "P", children: [{ nodeId: 1, nodeName: "#text", nodeValue: "s3ssionCook" }, { nodeId: 2, nodeName: "#text", nodeValue: "ieValue42" }] } },
    { parts: ["Authorization: Bearer abcdefgh", "ijklmnop0123"] },
  ];
  for (const payload of split) {
    const out = guardCdpPayload(payload, rules());
    assert.ok(!out.ok && out.refusal.reason === "redaction_refused", JSON.stringify(payload));
  }
  const fine = guardCdpPayload({ a: "Sign", b: "in" }, rules());
  assert.ok(fine.ok);
});
