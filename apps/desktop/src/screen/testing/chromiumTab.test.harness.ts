// The Desktop browser operations (ScreenTabOps -> AutomationActions -> AutomationDomHelpers -> CDP) on a real headless page.
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { createAutomationActions, type ActionContext } from "../../preview/automation/AutomationActions.ts";
import { createAutomationDomHelpers, type LiveSession } from "../../preview/automation/AutomationDomHelpers.ts";
import { checkCdpParams, type AgentTabRef, type AutomationPort, type AutomationRefusal, type CdpLease } from "../../preview/automation/AutomationPort.ts";
import { openHeadlessPage } from "../../preview/automation/testing/headlessChrome.test.harness.ts";
import { serveExtendedTabOp } from "../ScreenTabOps.ts";
import type { ScreenTabOutcome } from "../ScreenTabVerify.ts";

const REF: AgentTabRef = { threadId: "env:thread", tabId: "tab-1", generation: 1 };
const EPOCH = "0123456789abcdef0123456789abcdef";

export interface ChromiumTab {
  readonly open: (path: string) => Promise<void>;
  readonly evaluate: (expression: string) => Promise<unknown>;
  readonly run: (op: string, request: Record<string, unknown>) => Promise<ScreenTabOutcome>;
  /** Every command the leases sent since the last open(), and how many leases there were. */
  readonly sent: Array<{ readonly method: string; readonly params: Record<string, unknown> }>;
  readonly leases: () => number;
  readonly close: () => Promise<void>;
}

export async function openChromiumTab(pages: Readonly<Record<string, string>>): Promise<ChromiumTab> {
  const server = NodeHttp.createServer((request, response) => {
    response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    response.end(pages[request.url ?? ""] ?? "");
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  const page = await openHeadlessPage();
  await page.sendCommand("Page.enable");
  await page.sendCommand("DOM.enable");

  const send = (method: string, params: Record<string, unknown> = {}) => page.sendCommand(method, params);
  const session: LiveSession = { isDestroyed: () => false, isDevToolsOpened: () => false, send, sendMain: send };
  const dom = createAutomationDomHelpers(async () => session);
  const tabRecord = { url: origin, surfaceGeneration: 1, threadKey: REF.threadId, tabId: REF.tabId, generation: 1, controller: "agent", closed: false, kept: false };
  const receipts = new Map<string, unknown>();
  const actions = createAutomationActions({
    threadKey: REF.threadId,
    tabs: { ...dom, hasOpenDialog: () => false, readCookies: async () => [] },
    fence: { isFenced: async () => false, isNodeSecretFilled: async () => false, withOriginGate: async (_threadKey: string, _origin: string | null, work: () => Promise<unknown>) => work() },
    sessions: { knownValues: () => [] },
    live: () => ({ tab: tabRecord, state: { navStatus: { kind: "Idle" } } }),
    now: () => performance.now(),
    ledger: () => ({
      reserve: (id: string) => (receipts.has(id) ? { kind: "replay", receipt: receipts.get(id) } : { kind: "new" }),
      settle: (id: string, receipt: unknown) => (receipts.set(id, receipt), receipt),
    }),
  } as unknown as ActionContext);

  const sent: ChromiumTab["sent"] = [];
  let leases = 0;
  const lease: CdpLease = {
    leaseId: "lease-1",
    ref: REF,
    async send(method, params = {}, requestId) {
      const admitted = checkCdpParams(method, params);
      if ("kind" in admitted) return admitted;
      sent.push({ method, params: admitted.params });
      const { frameId: _frameId, ...own } = admitted.params;
      try {
        const result = (await page.sendCommand(method, own)) as Record<string, never>;
        return { result, ...(requestId ? { receipt: { kind: "dispatched" as const, requestId, ref: REF, at: 1 } } : {}) };
      } catch {
        return { kind: "refused", reason: "unavailable" } as AutomationRefusal;
      }
    },
    hold: async () => undefined, end() {},
  };
  const port = {
    ...actions,
    cdp: async () => ((leases += 1), lease),
    tabStatus: async () => ({ tabId: REF.tabId, url: origin, title: "", loading: false, canGoBack: false, canGoForward: false, controller: "agent", navPhase: "loaded", surfaceGeneration: 1, kept: false }),
    querySelector: async (_ref: AgentTabRef, selector: string) => {
      const found = await dom.querySelector(REF.tabId, selector);
      return found !== null && typeof found === "object" ? found : ({ kind: "refused", reason: "unavailable" } as AutomationRefusal);
    },
    observe: async () => ({ elements: [], frames: [], title: "", url: origin, surfaceGeneration: 1 }),
  } as unknown as AutomationPort;

  let seq = 0;
  return {
    sent,
    leases: () => leases,
    async open(path) {
      const loaded = new Promise<void>((resolve) => {
        const listener = (_event: unknown, method: string): void => {
          if (method !== "Page.loadEventFired") return;
          page.off("message", listener);
          resolve();
        };
        page.on("message", listener);
      });
      await page.sendCommand("Page.navigate", { url: `${origin}${path}` });
      await loaded;
      sent.length = 0;
      leases = 0;
    },
    async evaluate(expression) {
      const reply = (await page.sendCommand("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })) as { result?: { value?: unknown } };
      return reply.result?.value;
    },
    run(op, request) {
      seq += 1;
      const now = () => performance.now();
      return serveExtendedTabOp({ port, op, id: `${EPOCH}.t:${seq}`, tabRef: REF, request: { op, ...request }, deadline: now() + 10_000, now, maxReplyBytes: 1_000_000 });
    },
    async close() {
      await page.close();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}
