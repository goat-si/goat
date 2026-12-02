// Red->green tests for R2-F1 Parts 2 & 3:
// - AutomationDomHelpers.fillSecretField (DOM.focus, activeElement check, origin/iframe/control checks, zero mouse clicks)
// - AutomationPorts.fillSecret (DeliverySession.remember across tabs, refusal mapping, redaction_history_lost, no leaks)
// - ScreenTabOps fill_secret relay op (no point targets, no coordinate clicking, selector/ref resolution, effecting throw)
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { createAutomationDomHelpers } from "./AutomationDomHelpers.ts";
import type { AgentTabRef, AutomationPort } from "./AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { serveRequest } from "../../screen/ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-secret";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;

interface FakeOption {
  value: string;
  label?: string;
  textContent?: string;
  disabled?: boolean;
  selected: boolean;
}

interface FakeElement {
  tagName: string;
  type?: string;
  disabled?: boolean;
  readOnly?: boolean;
  isConnected?: boolean;
  ownerDocument: unknown;
  value?: string;
  options?: FakeOption[];
  dispatchedEvents: string[];
  dispatchEvent(ev: { type: string }): boolean;
}

function makeFakeDomSession(opts: {
  origin: string;
  isTopWindow?: boolean;
  element: Omit<FakeElement, "ownerDocument" | "dispatchedEvents" | "dispatchEvent"> & {
    ownerDocument?: unknown;
  };
  focusLandsOnElement?: boolean;
  originAfterFocus?: string;
  resolveReturnsEmpty?: boolean;
  throwAfterSelectMutation?: boolean;
}) {
  const sent: Array<{ readonly method: string; readonly params: Record<string, unknown> }> = [];
  const doc: { activeElement: unknown } = { activeElement: null };
  const el: FakeElement = {
    ...opts.element,
    ownerDocument: opts.element.ownerDocument === undefined ? doc : opts.element.ownerDocument,
    dispatchedEvents: [],
    dispatchEvent(ev) {
      this.dispatchedEvents.push(ev.type);
      return true;
    },
  };
  let currentOrigin = opts.origin;
  const topWindow = opts.isTopWindow === false ? {} : null;
  const win: { location: { origin: string }; top: unknown } = {
    location: {
      get origin() {
        return currentOrigin;
      },
    },
    top: null,
  };
  win.top = topWindow ?? win;

  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params = {}) => {
      sent.push({ method, params });
      if (method === "DOM.resolveNode") {
        return opts.resolveReturnsEmpty ? { object: {} } : { object: { objectId: "obj-42" } };
      }
      if (method === "DOM.focus") {
        if (opts.originAfterFocus !== undefined) currentOrigin = opts.originAfterFocus;
        doc.activeElement = opts.focusLandsOnElement === false ? { tagName: "IFRAME" } : el;
        return {};
      }
      if (method === "Runtime.callFunctionOn") {
        const fnSrc = String(params["functionDeclaration"] ?? "");
        const args = ((params["arguments"] as Array<{ value: unknown }>) ?? []).map((a) => a.value);
        const FakeEvent = class {
          readonly type: string;
          constructor(type: string) {
            this.type = type;
          }
        };
        const runner = new Function("window", "document", "Event", `return (${fnSrc});`) as (
          w: unknown,
          d: unknown,
          e: unknown,
        ) => (...a: unknown[]) => unknown;
        const value = runner(win, doc, FakeEvent).apply(el, args);
        if (opts.throwAfterSelectMutation && fnSrc.includes("match.selected = true")) {
          throw new Error("cdp channel closed after select mutation");
        }
        return { result: { value } };
      }
      return {};
    },
  }));

  return { helpers, sent, el, doc };
}

test("fillSecretField focuses via DOM.focus, checks activeElement, types without mouse clicks, and releases objectId", async () => {
  const secret = "s3cr3t-p@ssword-9911";
  const { helpers, sent } = makeFakeDomSession({
    origin: "https://login.example.test",
    element: { tagName: "INPUT", type: "password", disabled: false, readOnly: false, isConnected: true },
  });

  const status = await helpers.fillSecretField(
    "tab-1",
    { origin: "https://login.example.test", backendNodeId: 77 },
    secret,
  );

  assert.equal(status, "ok");
  assert.ok(sent.some((c) => c.method === "DOM.focus" && c.params["backendNodeId"] === 77));
  assert.ok(sent.some((c) => c.method === "Input.dispatchKeyEvent" && (c.params["commands"] as string[] | undefined)?.includes("selectAll")));
  assert.ok(sent.some((c) => c.method === "Input.dispatchKeyEvent" && (c.params["commands"] as string[] | undefined)?.includes("deleteBackward")));
  assert.ok(sent.some((c) => c.method === "Input.insertText" && c.params["text"] === secret));
  assert.ok(sent.some((c) => c.method === "Runtime.releaseObject" && c.params["objectId"] === "obj-42"));
  assert.equal(sent.some((c) => c.method === "Input.dispatchMouseEvent"), false, "fillSecret must NEVER click by coordinates");
});

test("fillSecretField refuses field_mismatch when overlay or iframe steals focus after DOM.focus", async () => {
  const { helpers, sent } = makeFakeDomSession({
    origin: "https://login.example.test",
    element: { tagName: "INPUT", type: "password", disabled: false, readOnly: false, isConnected: true },
    focusLandsOnElement: false,
  });

  const status = await helpers.fillSecretField(
    "tab-1",
    { origin: "https://login.example.test", backendNodeId: 77 },
    "top-secret-overlay",
  );

  assert.equal(status, "field_mismatch");
  assert.equal(sent.some((c) => c.method === "Input.dispatchKeyEvent"), false);
  assert.equal(sent.some((c) => c.method === "Input.insertText"), false);
  assert.equal(sent.some((c) => c.method === "Input.dispatchMouseEvent"), false);
  assert.ok(sent.some((c) => c.method === "Runtime.releaseObject"));
});

test("fillSecretField refuses origin_mismatch (pre-focus and post-focus TOCTOU) without typing", async () => {
  const pre = makeFakeDomSession({
    origin: "https://evil.example.test",
    element: { tagName: "INPUT", type: "password", disabled: false, readOnly: false },
  });
  const preStatus = await pre.helpers.fillSecretField(
    "tab-1",
    { origin: "https://login.example.test", backendNodeId: 77 },
    "secret-1",
  );
  assert.equal(preStatus, "origin_mismatch");
  assert.equal(pre.sent.some((c) => c.method === "DOM.focus"), false);
  assert.equal(pre.sent.some((c) => c.method === "Input.insertText"), false);

  const post = makeFakeDomSession({
    origin: "https://login.example.test",
    originAfterFocus: "https://evil.example.test",
    element: { tagName: "INPUT", type: "password", disabled: false, readOnly: false },
  });
  const postStatus = await post.helpers.fillSecretField(
    "tab-1",
    { origin: "https://login.example.test", backendNodeId: 77 },
    "secret-2",
  );
  assert.equal(postStatus, "origin_mismatch");
  assert.equal(post.sent.some((c) => c.method === "Input.insertText"), false);
});

test("fillSecretField refuses iframes, nested frame contexts, foreign ownerDocument, disabled/readOnly/non-text inputs", async () => {
  const cases = [
    { name: "iframe tag", opts: { origin: "https://a.test", element: { tagName: "IFRAME" } } },
    { name: "div tag", opts: { origin: "https://a.test", element: { tagName: "DIV" } } },
    { name: "nested iframe window", opts: { origin: "https://a.test", isTopWindow: false, element: { tagName: "INPUT", type: "password" } } },
    { name: "foreign ownerDocument", opts: { origin: "https://a.test", element: { tagName: "INPUT", type: "password", ownerDocument: {} } } },
    { name: "disabled input", opts: { origin: "https://a.test", element: { tagName: "INPUT", type: "password", disabled: true } } },
    { name: "readOnly input", opts: { origin: "https://a.test", element: { tagName: "INPUT", type: "password", readOnly: true } } },
    { name: "file input", opts: { origin: "https://a.test", element: { tagName: "INPUT", type: "file" } } },
  ];
  for (const c of cases) {
    const { helpers, sent } = makeFakeDomSession(c.opts);
    const status = await helpers.fillSecretField("tab-1", { origin: "https://a.test", backendNodeId: 12 }, "never-type-me");
    assert.equal(status, "field_mismatch", c.name);
    assert.equal(sent.some((cmd) => cmd.method === "DOM.focus"), false, `${c.name} should not focus`);
    assert.equal(sent.some((cmd) => cmd.method === "Input.insertText"), false, `${c.name} should not insertText`);
  }
});

test("fillSecretField sets verified <select> option, refuses missing option, and clears <input> on empty value", async () => {
  const { helpers, el, sent } = makeFakeDomSession({
    origin: "https://pay.example.test",
    element: {
      tagName: "SELECT",
      disabled: false,
      value: "",
      options: [
        { value: "01", label: "January", selected: false },
        { value: "12", label: "December", selected: false },
      ],
    },
  });
  const ok = await helpers.fillSecretField("tab-1", { origin: "https://pay.example.test", backendNodeId: 33 }, "12");
  assert.equal(ok, "ok");
  assert.equal(el.value, "12");
  assert.deepEqual(el.dispatchedEvents, ["input", "change"]);
  assert.equal(sent.some((c) => c.method === "Input.dispatchMouseEvent"), false);

  const missing = await helpers.fillSecretField("tab-1", { origin: "https://pay.example.test", backendNodeId: 33 }, "99");
  assert.equal(missing, "field_mismatch");

  // R3-F2: a channel failure during the <select> mutation MUST reject as dispatch-started
  // (so AutomationPorts settles as unknown/lost_channel instead of refused/nothingSent).
  const postMutErr = makeFakeDomSession({
    origin: "https://pay.example.test",
    throwAfterSelectMutation: true,
    element: {
      tagName: "SELECT",
      disabled: false,
      value: "",
      options: [{ value: "12", label: "December", selected: false }],
    },
  });
  await assert.rejects(
    () => postMutErr.helpers.fillSecretField("tab-1", { origin: "https://pay.example.test", backendNodeId: 33 }, "12"),
    /fillSecret dispatch failed/,
  );
  assert.equal(postMutErr.el.value, "12");

  const empty = makeFakeDomSession({
    origin: "https://pay.example.test",
    element: { tagName: "INPUT", type: "password", disabled: false, readOnly: false },
  });
  assert.equal(await empty.helpers.fillSecretField("tab-1", { origin: "https://pay.example.test", backendNodeId: 34 }, ""), "ok");
  assert.equal(empty.sent.some((c) => c.method === "Input.insertText"), false);
  assert.ok(empty.sent.some((c) => c.method === "Input.dispatchKeyEvent" && (c.params["commands"] as string[] | undefined)?.includes("deleteBackward")));
});

function makeObserveSources(url: string, text: string) {
  const strings = ["", "#document", "BODY", "#text", "visible", "none", url, "frame-1", text];
  return {
    snapshot: {
      strings,
      documents: [
        {
          documentURL: 6,
          frameId: 7,
          nodes: {
            parentIndex: [-1, 0, 1],
            nodeType: [9, 1, 3],
            nodeName: [1, 2, 3],
            backendNodeId: [1, 2, 3],
            attributes: [[], [], []],
          },
          layout: {
            nodeIndex: [2],
            bounds: [[0, 0, 200, 20]],
            styles: [[4, 5, 5]],
            text: [8],
          },
        },
      ],
    },
    ax: [{ backendDOMNodeId: 3, role: { value: "StaticText" }, name: { value: text } }],
    frameTree: { frame: { id: "frame-1", url }, childFrames: [] },
    title: "Page",
    cookies: [],
  };
}

test("port.fillSecret remembers secret in DeliverySession across tabs for evaluate & observe, maps refusals, and fails closed on history loss", async () => {
  const secret = "VaultSecret-4488-Alpha";
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let tabSeq = 0;
  let fillCalls = 0;
  let nextFillStatus: "ok" | "origin_mismatch" | "field_mismatch" | "devtools_open" | "unavailable" | null = "ok";

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `tab-${++tabSeq}`,
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const s: DesktopPreviewTabState = {
            tabId: rt,
            webContentsId: 100 + tabSeq,
            navStatus: { kind: "Success", url, title: "Site" },
            canGoBack: false,
            canGoForward: false,
            zoomFactor: 1,
            pictureInPicture: false,
            colorScheme: "system",
            audioMuted: false,
            audible: false,
            controller: "agent",
            capturing: false,
            updatedAt: "now",
          };
          states.set(rt, s);
          for (const listener of subs) listener(rt, s);
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        subs.add(listener);
        return () => subs.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async () => ({}),
      }),
      observeSources: async (id) => {
        const s = states.get(id);
        const url = s && s.navStatus.kind !== "Idle" ? s.navStatus.url : "https://site.test/";
        return makeObserveSources(url, `Echoed ${secret} on page`);
      },
      evaluateExpression: async () => ({ value: { leaked: `Value is ${secret}` } }),
      querySelector: async () => ({ backendNodeId: 55 }),
      fillSecretField: async () => {
        fillCalls += 1;
        return nextFillStatus;
      },
    },
  });

  const port = ports.portFor(THREAD);
  const tabA = (await port.openAgentTab({ requestId: reqId(1), url: "https://site.test/login" })) as AgentTabRef;
  const tabB = (await port.openAgentTab({ requestId: reqId(2), url: "https://other.test/echo" })) as AgentTabRef;

  // Origin mismatch checked against live tab URL before calling fillSecretField.
  const wrongOrigin = await port.fillSecret(reqId(3), tabA, { origin: "https://wrong.test", backendNodeId: 55 }, secret);
  assert.equal(wrongOrigin.kind, "refused");
  assert.equal(wrongOrigin.reason, "origin_mismatch");
  assert.equal(fillCalls, 0);

  // Refusals from fillSecretField are mapped to AutomationRefusal (never swallowed as dispatched).
  for (const [status, expected] of [
    ["origin_mismatch", "origin_mismatch"],
    ["field_mismatch", "field_mismatch"],
    ["devtools_open", "devtools_open"],
    ["unavailable", "unavailable"],
    [null, "tab_closed"],
  ] as const) {
    nextFillStatus = status;
    const res = await port.fillSecret(
      reqId(10 + fillCalls),
      tabA,
      { origin: "https://site.test", backendNodeId: 55 },
      secret,
    );
    assert.equal(res.kind, "refused", `status=${String(status)}`);
    assert.equal(res.reason, expected, `status=${String(status)}`);
    assert.ok(!res.message.includes(secret));
  }

  // Successful fillSecret remembers secret in DeliverySession BEFORE dispatch.
  nextFillStatus = "ok";
  const callsBeforeOk = fillCalls;
  const filled = await port.fillSecret(reqId(20), tabA, { origin: "https://site.test", backendNodeId: 55 }, secret);
  assert.equal(filled.kind, "dispatched");
  assert.equal(fillCalls, callsBeforeOk + 1);

  // Replay of same requestId returns dispatched without filling again.
  const replayed = await port.fillSecret(reqId(20), tabA, { origin: "https://site.test", backendNodeId: 55 }, secret);
  assert.equal(replayed.kind, "dispatched");
  assert.equal(fillCalls, callsBeforeOk + 1);

  // Subsequent evaluate & observe on tab A AND tab B in the same thread MUST mask the filled secret!
  const evalA = await port.evaluate(reqId(21), tabA, "({ leaked: document.body.textContent })");
  assert.equal(evalA.receipt.kind, "dispatched");
  assert.ok(!JSON.stringify(evalA.result).includes(secret), "tab A evaluate leaked filled secret");

  const obsA = await port.observe(tabA);
  assert.ok(!("kind" in obsA));
  assert.ok(!JSON.stringify(obsA).includes(secret), "tab A observe leaked filled secret");

  const evalB = await port.evaluate(reqId(22), tabB, "({ leaked: document.body.textContent })");
  assert.equal(evalB.receipt.kind, "dispatched");
  assert.ok(!JSON.stringify(evalB.result).includes(secret), "tab B evaluate leaked filled secret");

  const obsB = await port.observe(tabB);
  assert.ok(!("kind" in obsB));
  assert.ok(!JSON.stringify(obsB).includes(secret), "tab B observe leaked filled secret");

  // Exceeding masking memory bounds (maxValueChars = 16_384) refuses redaction_history_lost and does NOT dispatch.
  const callsBeforeOverflow = fillCalls;
  const hugeSecret = "X".repeat(20_000);
  const overflow = await port.fillSecret(reqId(23), tabA, { origin: "https://site.test", backendNodeId: 55 }, hugeSecret);
  assert.equal(overflow.kind, "refused");
  assert.equal(overflow.reason, "redaction_history_lost");
  assert.equal(fillCalls, callsBeforeOverflow);

  ports.destroy();
});

test("ScreenTabOps fill_secret resolves ref/selector, refuses point targets, never clicks coordinates, and treats throw as unknown", async () => {
  const fillCalls: Array<{ requestId: string; ref: AgentTabRef; target: { origin: string; backendNodeId: number }; value: string }> = [];
  let cdpCalled = false;
  const tabRef: AgentTabRef = { threadId: THREAD, tabId: "tab-1", generation: 1 };
  const fakePort = {
    version: 1,
    threadId: THREAD,
    epoch: EPOCH,
    cdp: async () => {
      cdpCalled = true;
      throw new Error("cdp lease must not be opened for fill_secret");
    },
    querySelector: async (_ref: AgentTabRef, selector: string) => ({ backendNodeId: selector === "#pw" ? 88 : null }),
    fillSecret: async (
      requestId: string,
      ref: AgentTabRef,
      target: { origin: string; backendNodeId: number },
      value: string,
    ) => {
      fillCalls.push({ requestId, ref, target, value });
      return { kind: "dispatched" as const, requestId, ref, at: 1 };
    },
  } as unknown as AutomationPort;

  // Point targets are NEVER allowed for fill_secret.
  const pointRes = await serveRequest(
    fakePort,
    reqId(1),
    { op: "fill_secret", tabRef, target: { kind: "point", point: { x: 50, y: 50 } }, origin: "https://site.test", text: "pw" },
    60_000,
    () => 0,
  );
  assert.deepEqual(pointRes, { kind: "refused", reason: "params_not_allowed" });

  // Missing/empty origin or non-string text refused.
  assert.deepEqual(
    await serveRequest(
      fakePort,
      reqId(2),
      { op: "fill_secret", tabRef, target: { kind: "ref", elementRef: { backendNodeId: 10 } }, origin: "", text: "pw" },
      60_000,
      () => 0,
    ),
    { kind: "refused", reason: "params_not_allowed" },
  );
  assert.deepEqual(
    await serveRequest(
      fakePort,
      reqId(3),
      { op: "fill_secret", tabRef, target: { kind: "ref", elementRef: { backendNodeId: 10 } }, origin: "https://site.test", text: 123 },
      60_000,
      () => 0,
    ),
    { kind: "refused", reason: "params_not_allowed" },
  );

  // Element ref target resolves directly and calls port.fillSecret without CDP lease / mouse click.
  const refRes = await serveRequest(
    fakePort,
    reqId(4),
    { op: "fill_secret", tabRef, target: { kind: "ref", elementRef: { backendNodeId: 10 } }, origin: "https://site.test", text: "secret-a" },
    60_000,
    () => 0,
  );
  assert.equal(refRes.kind, "ok");
  assert.deepEqual(fillCalls[0]?.target, { origin: "https://site.test", backendNodeId: 10 });
  assert.equal(fillCalls[0]?.value, "secret-a");

  // Selector target resolves via querySelector and calls port.fillSecret without CDP lease / mouse click.
  const selRes = await serveRequest(
    fakePort,
    reqId(5),
    { op: "fill_secret", tabRef, target: { kind: "selector", selector: "#pw" }, origin: "https://site.test", text: "secret-b" },
    60_000,
    () => 0,
  );
  assert.equal(selRes.kind, "ok");
  assert.deepEqual(fillCalls[1]?.target, { origin: "https://site.test", backendNodeId: 88 });
  assert.equal(cdpCalled, false);

  // Throw-after-dispatch maps effecting op fill_secret to unknown/lost_channel.
  const throwingPort = {
    ...fakePort,
    fillSecret: async () => {
      throw new Error("channel lost");
    },
  } as unknown as AutomationPort;
  const thrown = await serveRequest(
    throwingPort,
    reqId(6),
    { op: "fill_secret", tabRef, target: { kind: "ref", elementRef: { backendNodeId: 10 } }, origin: "https://site.test", text: "secret-c" },
    60_000,
    () => 0,
  );
  assert.deepEqual(thrown, { kind: "unknown", reason: "lost_channel" });
});
