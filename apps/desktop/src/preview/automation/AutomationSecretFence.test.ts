import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationTabSource } from "./AutomationPorts.ts";
import { cancelRelayRequest, newAutomationEpoch, type AgentTabRef } from "./AutomationPort.ts";
import { createSecretFence } from "./AutomationSecretFence.ts";
import { readyCdpStub, state } from "./testing/automationPorts.test.harness.ts";

const PAGE = "https://app.example.test";
const FRAME = "https://idp.example.test";
/** An observed field in a frame of another origin. */
const IN_FRAME = { kind: "ref", elementRef: { backendNodeId: 7, frameId: "frame-idp" } };

/** Agent tabs of one thread on a build whose fills and scripts are `tabs`; each page keeps one document until `navigate`. */
function browser(tabs: Partial<AutomationTabSource>) {
  const epoch = newAutomationEpoch();
  const states = new Map<string, ReturnType<typeof state>>();
  const loaders = new Map<string, string>();
  const listeners = new Set<(id: string, s: ReturnType<typeof state>) => void>();
  const show = (id: string, url: string, loader: string) => {
    loaders.set(id, loader);
    const shown = state(id, { webContentsId: 9, navStatus: { kind: "Success", url, title: "" } });
    states.set(id, shown);
    for (const listener of [...listeners]) listener(id, shown);
  };
  let opened = 0;
  let seq = 0;
  const ports = createAutomationPorts({
    epoch,
    newTabId: () => `tab-${(opened += 1)}`,
    renderer: {
      open: ({ threadKey, tabId, url }) => (show(runtimeTabIdFor(threadKey, tabId) ?? "", url, `${tabId}-first`), true),
      close: () => true,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      mainFrameLoaderId: async (id) => loaders.get(id) ?? null,
      observeSources: async (id) => emptyPage(urlOf(states.get(id))),
      cdp: async () => readyCdpStub(),
      evaluateExpression: async () => ({ value: 1 }),
      ...tabs,
    },
  });
  const port = ports.portFor("env-1:thread-fence");
  const serve = (request: Record<string, unknown>) =>
    serveRequest(port, `${epoch}.fence:${(seq += 1)}`, request as Parameters<typeof serveRequest>[2], 60_000, () => 0);
  return {
    show,
    stop: () => cancelRelayRequest(`${epoch}.fence:${seq}`),
    open: async (url: string) => (await port.openAgentTab({ requestId: `${epoch}.fence:${(seq += 1)}`, url })) as AgentTabRef,
    fill: (tabRef: AgentTabRef, request: Record<string, unknown>) => serve({ op: "fill_login", tabRef, origin: PAGE, username: "jun", password: "pw-canary-1", ...request }),
    evaluate: async (tabRef: AgentTabRef) => {
      const outcome = await serve({ op: "evaluate", tabRef, expression: "1" });
      return outcome.kind === "ok" ? "ok" : outcome.reason;
    },
    [Symbol.dispose]: () => ports.destroy(),
  };
}

const urlOf = (shown: ReturnType<typeof state> | undefined): string =>
  shown !== undefined && shown.navStatus.kind !== "Idle" ? shown.navStatus.url : "about:blank";

/**
 * A refused fill answers with its reason and submission_diagnostics (#7637), and with nothing else: the attempt events name
 * phases and origin rejections only, never the credential.
 */
function assertRefused(
  outcome: Awaited<ReturnType<typeof serveRequest>>,
  reason: string,
  terminalRejection: "request_origin" | "child_frame_origin" | null,
  message?: string,
): void {
  const { submission_diagnostics: diagnostics, ...rest } = outcome;
  assert.deepEqual(rest, { kind: "refused", reason }, message);
  assert.ok(diagnostics !== undefined, message);
  assert.equal(diagnostics.terminal_rejection, terminalRejection, message);
  assert.equal(diagnostics.attempt_events.at(-1)?.outcome, "rejected", message);
  for (const secret of ["pw-canary-1", "jun"]) assert.ok(!JSON.stringify(outcome).includes(secret), message);
}

/** What observing a page without content reads. */
const emptyPage = (url: string) =>
  ({
    title: "",
    cookies: [],
    cookiesComplete: true,
    metadataSourcesComplete: true,
    ax: [],
    frameTree: { frame: { id: "main", url } },
    snapshot: {
      strings: [url, "main", "#document"],
      documents: [
        {
          documentURL: 0,
          frameId: 1,
          nodes: { parentIndex: [-1], nodeType: [9], nodeName: [2], backendNodeId: [1], attributes: [[]], inputValue: { index: [], value: [] } },
          layout: { nodeIndex: [], styles: [], bounds: [], text: [] },
        },
      ],
    },
  }) as unknown as Awaited<ReturnType<AutomationTabSource["observeSources"]>>;

describe("secret fence: a login typed in steps", () => {
  it("leaves the page open to scripts after a step that typed only the username", async () => {
    using h = browser({ fillLoginFields: async () => ({ delivery: "partial", filledFields: ["username"] }) });
    const tab = await h.open(`${PAGE}/email`);
    const filled = await h.fill(tab, {});
    assert.deepEqual(filled.kind === "ok" && filled.value, { filled: true, delivery: "partial", filledFields: ["username"] });
    assert.equal(await h.evaluate(tab), "ok");
  });

  it("fences the page whenever the password was typed or may have been", async () => {
    for (const filledFields of [["username", "password"], ["password"], [], ["username", "other"]]) {
      using h = browser({ fillLoginFields: async () => ({ delivery: "partial", filledFields }) });
      const tab = await h.open(`${PAGE}/login`);
      assert.equal((await h.fill(tab, {})).kind, "ok");
      assert.equal(await h.evaluate(tab), "redaction_refused", filledFields.join());
    }
    for (const unproven of ["unavailable", "unknown_after_effect"] as const) {
      using h = browser({ fillLoginFields: async () => unproven });
      const tab = await h.open(`${PAGE}/login`);
      assert.notEqual((await h.fill(tab, {})).kind, "ok");
      assert.notEqual(await h.evaluate(tab), "ok", unproven);
    }
  });
});

describe("secret fence: a field in a frame of another origin", () => {
  const complete = { delivery: "complete", filledFields: ["username", "password"] } as const;

  it("hands the frame's own origin to the fill, and fences the page and that origin afterwards", async () => {
    const seen: unknown[] = [];
    using h = browser({ fillLoginFields: async (_tab, node, _login, origin, frameId) => (seen.push([node, origin, frameId]), complete) });
    const tab = await h.open(`${PAGE}/login`);
    const sibling = await h.open(`${FRAME}/account`);
    // Without a frame the field is the page's own, so the page's origin still decides.
    assertRefused(await h.fill(tab, { origin: FRAME }), "origin_mismatch", "request_origin");
    assertRefused(await h.fill(tab, { origin: FRAME, target: { kind: "ref", elementRef: { backendNodeId: 7 } } }), "origin_mismatch", "request_origin");
    assert.deepEqual(seen, []);
    assert.equal((await h.fill(tab, { origin: FRAME, target: IN_FRAME })).kind, "ok");
    assert.deepEqual(seen, [[7, FRAME, "frame-idp"]]);
    assert.equal(await h.evaluate(tab), "redaction_refused");
    assert.equal(await h.evaluate(sibling), "redaction_refused");
    h.show(tab.tabId, `${PAGE}/home`, "second");
    assert.equal(await h.evaluate(tab), "ok");
  });

  it("refuses a frame of another origin or inside another site, and fences nothing", async () => {
    for (const [reason, rejection] of [["origin_mismatch", "request_origin"], ["top_origin_mismatch", "child_frame_origin"]] as const) {
      using h = browser({ fillLoginFields: async () => reason, fillSecretField: async () => reason });
      const tab = await h.open(`${PAGE}/login`);
      for (const kind of [{}, { op: "fill_secret", kind: "secret", value: "pw-canary-1" }]) assertRefused(await h.fill(tab, { ...kind, origin: FRAME, target: IN_FRAME }), reason, rejection);
      assert.equal(await h.evaluate(tab), "ok");
    }
  });

  it("refuses the fill once a script ran in the page around the frame or on the frame's origin", async () => {
    for (const evaluatedOn of ["page", "frame origin"]) {
      let fills = 0;
      using h = browser({ fillLoginFields: async () => ((fills += 1), complete) });
      const tab = await h.open(`${PAGE}/login`);
      const sibling = await h.open(`${FRAME}/account`);
      assert.equal(await h.evaluate(evaluatedOn === "page" ? tab : sibling), "ok");
      assertRefused(await h.fill(tab, { origin: FRAME, target: IN_FRAME }), "redaction_refused", null, evaluatedOn);
      assert.equal(fills, 0);
    }
  });

  it("types no card after a stop or once a script ran on its gateway's origin, and fences that origin otherwise", async () => {
    const gateway = "https://js.stripe.com";
    for (const [before, reason, after] of [["script", "redaction_refused", "ok"], ["stop", "expired", "ok"], ["", "ok", "redaction_refused"]] as const) {
      using h = browser({ fillCardFields: async (_tab, _node, _card, _origin, _frame, mayType) => {
        if (before === "stop") h.stop();
        return (await mayType?.(gateway)) ? { delivery: "complete", filledFields: ["number"] } : "stopped";
      } });
      const [tab, other] = [await h.open(`${PAGE}/pay`), await h.open(`${gateway}/docs`)];
      if (before === "script") assert.equal(await h.evaluate(other), "ok");
      const filled = await h.fill(tab, { op: "fill_card", number: "4111111111111111" });
      assert.equal(filled.kind === "ok" ? "ok" : filled.reason, reason);
      assert.equal(await h.evaluate(other), after, before);
    }
  });

  it("holds back scripts on the page while a frame fill is running", async () => {
    const started = Promise.withResolvers<void>();
    const typed = Promise.withResolvers<void>();
    let evaluated = 0;
    using h = browser({
      fillLoginFields: async () => (started.resolve(), await typed.promise, complete),
      evaluateExpression: async () => ((evaluated += 1), { value: 1 }),
    });
    const tab = await h.open(`${PAGE}/login`);
    const filling = h.fill(tab, { origin: FRAME, target: IN_FRAME });
    // A refused fill never starts typing.
    await Promise.race([started.promise, filling]);
    const evaluating = h.evaluate(tab);
    typed.resolve();
    assert.equal((await filling).kind, "ok");
    assert.equal(await evaluating, "redaction_refused");
    assert.equal(evaluated, 0);
  });

  it("finishes two fills whose page and frame origins are swapped", async () => {
    using h = browser({ fillLoginFields: async () => complete });
    const first = await h.open(`${PAGE}/login`);
    const second = await h.open(`${FRAME}/login`);
    const outcomes = await Promise.all([h.fill(first, { origin: FRAME, target: IN_FRAME }), h.fill(second, { origin: PAGE, target: IN_FRAME })]);
    assert.deepEqual(outcomes.map((outcome) => outcome.kind), ["ok", "ok"]);
  });
});

describe("secret fence: hibernation poster view (P4-E)", () => {
  it("lists every secret filled in any thread, once", () => {
    const fence = createSecretFence();
    assert.deepEqual(fence.allFilledSecrets(), []);
    const fill = (threadKey: string, runtimeTabId: string, secrets: string[]) =>
      fence.recordFill({ runtimeTabId, threadKey, origin: "https://example.com", failClosed: false, loaderIds: ["l"], historyEntryIds: [1], secrets });
    fill("thread-a", "tab-a", ["alpha-secret", "shared-secret"]);
    fill("thread-b", "tab-b", ["shared-secret", "beta-secret"]);
    assert.deepEqual([...fence.allFilledSecrets()].sort(), ["alpha-secret", "beta-secret", "shared-secret"]);
    assert.equal(fence.hasTabFence("tab-a"), true);
    assert.equal(fence.hasTabFence("tab-c"), false);
    fence.clear();
    assert.deepEqual(fence.allFilledSecrets(), []);
  });
});
