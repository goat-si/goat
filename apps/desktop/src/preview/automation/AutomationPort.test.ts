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

const ref: AgentTabRef = { threadId: "t1", tabId: "tab1", generation: 3 };
const live: { threadId: string; generation: number; controller: "agent" | "human" | "none"; devtoolsOpen: boolean } = { threadId: "t1", generation: 3, controller: "agent", devtoolsOpen: false };

// What the implementation passes: DOM attributes -> P3-V isSensitiveField (AX nodes are resolved to their DOM node there).
const attrsOf = (node: FieldLikeNode): Record<string, string> => {
  const list = Array.isArray(node["attributes"]) ? (node["attributes"] as string[]) : [];
  const out: Record<string, string> = {};
  for (let i = 0; i + 1 < list.length; i += 2) out[list[i] as string] = list[i + 1] as string;
  return out;
};
const rules = (axSensitive: ReadonlySet<number> = new Set()) => ({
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
  const ax = { nodes: [{ backendDOMNodeId: 7, role: { value: "textbox" }, value: { type: "string", value: "hunter2" } }] };
  const out = guardCdpPayload(ax, rules(new Set([7])));
  assert.ok(out.ok && !JSON.stringify(out.payload).includes("hunter2"));
  const kept = guardCdpPayload(ax, rules());
  assert.ok(kept.ok && JSON.stringify(kept.payload).includes("hunter2"));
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

test("the receipt ledger answers again after a lost channel and forgets the oldest past its limit", () => {
  const ledger = createReceiptLedger(2);
  assert.equal(ledger.get("r1"), null);
  ledger.record("r1", { kind: "dispatched", requestId: "r1", ref, at: 1 });
  ledger.record("r2", { kind: "unknown", requestId: "r2", ref, at: 2 });
  ledger.record("r3", { kind: "dispatched", requestId: "r3", ref, at: 3 });
  assert.equal(ledger.get("r1"), null);
  assert.equal(ledger.get("r2")?.kind, "unknown");
  assert.equal(ledger.get("r3")?.kind, "dispatched");
});

