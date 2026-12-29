// printPdf under the person's browserCaptureRedaction setting (captureRedactionPolicy.ts): what a print is checked for.
import assert from "node:assert/strict";
import { afterEach, describe, it } from "node:test";
import { createLeapfrogActions, type LeapfrogContext } from "./AutomationLeapfrogActions.ts";
import type { AgentTabRef } from "./AutomationPort.ts";
import { createSecretFence } from "./AutomationSecretFence.ts";
import { installAgentBrowserPolicy, type CaptureRedactionMode } from "./browserPolicy.ts";
import { createDeliverySessions } from "./DeliverySession.ts";

const LOCAL = "http://localhost:3000/";
const SITE = "https://example.com/";
const TOKEN = "page-token";
let generation = 1_000_000;
const install = (captureRedaction: CaptureRedactionMode) =>
  installAgentBrowserPolicy({ generation: ++generation, agentAccess: true, blockedBrowserHosts: [], captureRedaction });
afterEach(() => { install("all"); });

const print = async (url: string, text: string, options: { readonly filled?: string; readonly frame?: string; readonly documentOrigin?: string; readonly fillWhilePrinting?: string; readonly filledCount?: number } = {}) => {
  const ref: AgentTabRef = { threadId: "env:t", tabId: "tab-1", generation: 1 };
  const tab = { threadKey: "env:t", tabId: "tab-1", generation: 1, surfaceGeneration: 1, controller: "agent", url, closed: false, kept: false };
  const state = { tabId: "tab-1", navStatus: { kind: "Success", url, title: "" }, controller: "agent" };
  const fence = createSecretFence();
  if (options.filled !== undefined) {
    fence.recordFill({ runtimeTabId: "other", threadKey: "env:other", origin: "https://pay.example.com", failClosed: false, loaderIds: ["l"], historyEntryIds: [1], secrets: [options.filled] });
  }
  if (options.filledCount !== undefined) fence.beginFill("other", "env:other", "https://pay.example.com", Array.from({ length: options.filledCount }, (_, index) => "value-number-" + String(index)));
  const origin = options.documentOrigin ?? new URL(url).origin;
  const pdf = "%PDF-1.4\n1 0 obj << /Length 60 >> stream\nBT /F1 12 Tf (" + text + ") Tj ET\nendstream endobj\n%%EOF";
  const commands: string[] = [];
  const ctx = {
    threadKey: "env:t",
    tabs: {
      state: () => state,
      cdp: async () => ({
        devtoolsOpen: () => false,
        send: async (method: string) => {
          commands.push(method);
          if (method === "Page.getFrameTree") {
            return { frameTree: { frame: { securityOrigin: origin }, childFrames: options.frame ? [{ frame: { securityOrigin: options.frame } }] : [] } };
          }
          if (options.fillWhilePrinting !== undefined) fence.beginFill("other", "env:other", "https://pay.example.com", [options.fillWhilePrinting]);
          return { data: Buffer.from(pdf, "latin1").toString("base64") };
        },
      }),
      observeSources: async () => ({ snapshot: { strings: [text], documents: [] }, ax: [], cookies: [], title: "", frameTree: { frame: { id: "top", url, securityOrigin: origin } } }),
    },
    agentTabs: new Map([["tab-1", tab]]),
    sessions: createDeliverySessions({ redactText: (value) => value.replaceAll(TOKEN, "[REDACTED]"), replacement: "[REDACTED]" }),
    fence,
    live: () => ({ tab, state }),
    now: () => 0,
  } as unknown as LeapfrogContext;
  const printed = await createLeapfrogActions(ctx).printPdf(ref, {});
  if ("kind" in printed) {
    assert.ok(printed.kind === "refused" && printed.reason === "redaction_refused", JSON.stringify(printed));
    return "refused";
  }
  assert.ok(commands.includes("Page.printToPDF"));
  return "printed";
};

describe("printPdf and the capture setting", () => {
  const all = ["all", "skip-localhost", "off"] as const;
  const localModes = ["skip-localhost", "off"] as const;
  const filled = "filled-value-1";
  const foreign = { frame: "https://example.com" };
  for (const [name, modes, pages] of [
    ["refuses a page with a secret where the setting screens it and prints it where it does not", all, [
      [LOCAL, TOKEN, {}, ["refused", "printed", "printed"]],
      [SITE, TOKEN, {}, ["refused", "refused", "printed"]],
    ]],
    ["refuses another site's frame in a local page unless the setting is off", localModes, [
      [LOCAL, "plain", foreign, ["refused", "printed"]],
    ]],
    ["refuses a page that shows a value GOAT filled elsewhere in every mode", all, [
      [LOCAL, "code filled-value-1", { filled }, ["refused", "refused", "refused"]],
    ]],
    ["screens a sandboxed local document, which has no origin of its own", ["skip-localhost"], [
      [LOCAL, TOKEN, { documentOrigin: "://" }, ["refused"]],
      [LOCAL, TOKEN, { documentOrigin: "null" }, ["refused"]],
    ]],
    ["withholds the print when a fill starts while it runs", localModes, [
      [LOCAL, "code filled-value-1", { fillWhilePrinting: filled }, ["refused", "refused"]],
    ]],
    ["prints nothing once GOAT filled more values than it can look for", all, [
      [LOCAL, "plain", { filledCount: 4_097 }, ["refused", "refused", "refused"]],
    ]],
  ] as const) {
    it(name, async () => {
      for (const [i, mode] of modes.entries()) {
        install(mode);
        for (const [url, text, options, expected] of pages) {
          assert.equal(await print(url, text, options), expected[i], `${mode} ${url} ${JSON.stringify(options)}`);
        }
      }
    });
  }
});
