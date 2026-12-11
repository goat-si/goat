// Browser automation hardening (2026-12-11): raw CDP Network payloads are scrubbed before the network record reads
// them, clearStorage refuses identity-provider and payment origins, and observe() never reveals a password's length
// through the bullet run Chromium puts into accessible names.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { isSensitiveField } from "@goat2/secret-redaction";
import { createClearStorageAction } from "./AutomationClearStorage.ts";
import { buildHar } from "./AutomationHar.ts";
import type { InspectContext } from "./AutomationInspectActions.ts";
import { createNetworkRecorder } from "./AutomationNetworkRecorder.ts";
import { COOKIE, nestedNetworkPayload } from "./testing/nestedCdpNetworkPayload.ts";
import { buildObservationDraft, type AxNode, type DomSnapshot } from "./ObservationDraftBuilder.ts";

test("B-1: a network record fed ExtraInfo-shaped events never holds cookie or auth values, and neither does its HAR", () => {
  const recorder = createNetworkRecorder();
  const payload = nestedNetworkPayload();
  recorder.feed("Network.requestWillBeSent", payload, 10);
  recorder.feed("Network.requestWillBeSentExtraInfo", { requestId: "R1", ...(payload["extra"] as object) }, 11);
  recorder.feed("Network.responseReceivedExtraInfo", { requestId: "R1", ...(payload["extra"] as object) }, 12);
  recorder.feed("Network.responseReceived", { requestId: "R1", type: "XHR", response: { status: 200, mimeType: "application/json", headers: { "Set-Cookie": COOKIE, "content-type": "application/json" }, headersText: `Set-Cookie: ${COOKIE}` } }, 13);
  recorder.feed("Network.loadingFinished", { requestId: "R1", timestamp: 2, encodedDataLength: 10 }, 14);
  const { entries } = recorder.http();
  assert.equal(entries.length, 1);
  const json = JSON.stringify([entries, buildHar(entries, 0)]);
  assert.ok(!json.includes("SECRETCOOKIEVALUE42"), json);
  assert.ok(!json.includes("SECRETBEARERTOKEN42"), json);
  assert.deepEqual(entries[0]?.responseHeaders?.values, { "content-type": "application/json" });
});

function clearFixture(url: string) {
  const sent: string[] = [];
  const ctx = {
    live: () => ({ tab: { url }, state: { navStatus: { kind: "Success", url } } }),
    tabs: { hasOpenDialog: () => false, cdp: async () => ({ send: async (method: string) => { sent.push(method); if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "frame" } } }; if (method === "Page.createIsolatedWorld") return { executionContextId: 7 }; return { result: { value: true } }; } }) },
    effect: async (_id: string, _fingerprint: string, _ref: unknown, run: () => Promise<void>) => { await run(); return { kind: "dispatched", requestId: "req" }; },
  } as unknown as InspectContext;
  return { sent, clear: createClearStorageAction(ctx) };
}

test("B-1 RED: Storage.clearDataForOrigin never runs on an identity-provider or payment origin (or a parent of one)", async () => {
  const ref = { threadId: "thread", tabId: "tab", generation: 1 };
  for (const url of ["https://accounts.google.com/signin", "https://google.com/", "https://login.microsoftonline.com/x", "https://checkout.stripe.com/pay", "https://www.paypal.com/"]) {
    const { sent, clear } = clearFixture(url);
    const { receipt, origin } = await clear("req", ref, ["cookies", "local_storage"]);
    assert.equal(receipt.kind, "refused", url);
    assert.equal("reason" in receipt && receipt.reason, "blocked_host", url);
    assert.equal(origin, undefined, url);
    assert.deepEqual(sent, [], url);
  }
  const { sent, clear } = clearFixture("https://app.example/home");
  const { receipt } = await clear("req", ref, ["cookies"]);
  assert.equal(receipt.kind, "dispatched");
  assert.deepEqual(sent, ["Storage.clearDataForOrigin"]);
});

/** A login page: a label, a password field labelled by itself and its label, and a group labelled by both. */
function loginPage(password: string): { snap: DomSnapshot; ax: AxNode[] } {
  const strings: string[] = [];
  const s = (value: string) => {
    const at = strings.indexOf(value);
    return at >= 0 ? at : strings.push(value) - 1;
  };
  const nodes = [
    { type: 9, name: "#document", parent: -1, attrs: {} },
    { type: 1, name: "DIV", parent: 0, attrs: { role: "group", "aria-labelledby": "lbl pw" } },
    { type: 1, name: "LABEL", parent: 1, attrs: { id: "lbl" } },
    { type: 3, name: "#text", parent: 2, attrs: {}, text: "Password" },
    { type: 1, name: "INPUT", parent: 0, attrs: { id: "pw", type: "password", "aria-labelledby": "lbl pw" }, value: password },
    { type: 1, name: "BUTTON", parent: 0, attrs: { "aria-describedby": "pw" } },
  ];
  const layoutNodes = nodes.map((_, at) => at).filter((at) => nodes[at]?.type !== 9);
  const snap: DomSnapshot = {
    strings,
    documents: [{
      documentURL: s("https://app.example/login"),
      frameId: s("F0"),
      nodes: {
        parentIndex: nodes.map((node) => node.parent),
        nodeType: nodes.map((node) => node.type),
        nodeName: nodes.map((node) => s(node.name)),
        backendNodeId: nodes.map((_, at) => at + 1),
        attributes: nodes.map((node) => Object.entries(node.attrs).flatMap(([key, value]) => [s(key), s(value)])),
        inputValue: { index: [4], value: [s(password)] },
      },
      layout: {
        nodeIndex: layoutNodes,
        styles: layoutNodes.map(() => [s("visible"), s("none"), s("read-only")]),
        bounds: layoutNodes.map((at) => [0, at * 10, 100, 10]),
        text: layoutNodes.map((at) => (nodes[at]?.type === 3 ? s(nodes[at]?.text ?? "") : -1)),
      },
    }],
  };
  // Chromium's accessible names put one bullet per character of a hidden password value.
  const bullets = "\u2022".repeat(password.length);
  const ax: AxNode[] = [
    { backendDOMNodeId: 2, role: { value: "group" }, name: { value: `Password ${bullets}` } },
    { backendDOMNodeId: 5, role: { value: "textbox" }, name: { value: `Password ${bullets}` } },
    { backendDOMNodeId: 6, role: { value: "button" }, name: { value: `Sign in ${"\u25CF".repeat(password.length)}` } },
  ];
  return { snap, ax };
}

const names = (password: string) => {
  const { snap, ax } = loginPage(password);
  const { draft } = buildObservationDraft({ ref: { threadId: "env:t", tabId: "tab", generation: 1 }, surfaceGeneration: 1, title: "Login", snapshot: snap, ax, frameTree: { frame: { id: "F0", url: "https://app.example/login" } }, isSensitiveField });
  return draft.elements.filter((each) => each.role !== "text").map((each) => [each.role, each.name ?? ""]);
};

test("B-2 RED: accessible names never reveal a password's length; every bullet run becomes eight bullets", () => {
  const eight = "\u2022".repeat(8);
  const short = names("abc");
  const long = names("correct-horse-battery-staple");
  assert.deepEqual(short, [["group", `Password ${eight}`], ["textbox", `Password ${eight}`], ["button", `Sign in ${eight}`]]);
  assert.deepEqual(long, short);
  for (const [, name] of long) assert.ok(!/[\u2022\u25CF]{9,}/u.test(name ?? ""), name);
});

test("B-2: a single bullet used as a separator stays as it is", () => {
  const strings = ["https://a.example/", "F0", "#document", "A", "href", "/x"];
  const snap: DomSnapshot = {
    strings,
    documents: [{ documentURL: 0, frameId: 1, nodes: { parentIndex: [-1, 0], nodeType: [9, 1], nodeName: [2, 3], backendNodeId: [1, 2], attributes: [[], [4, 5]] }, layout: { nodeIndex: [1], styles: [[]], bounds: [[0, 0, 10, 10]], text: [-1] } }],
  };
  const { draft } = buildObservationDraft({ ref: { threadId: "env:t", tabId: "tab", generation: 1 }, surfaceGeneration: 1, title: "", snapshot: snap, ax: [{ backendDOMNodeId: 2, role: { value: "link" }, name: { value: "News \u2022 Sports" } }], frameTree: { frame: { id: "F0", url: "https://a.example/" } }, isSensitiveField });
  assert.equal(draft.elements[0]?.name, "News \u2022 Sports");
});
