// Security guards for credential fill retries: never auto-retry on origin shift, post-release, or unverified tabStatus; never leak credentials.
import assert from "node:assert/strict";
import test from "node:test";
import type { AgentTabRef, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";
import { serveFillLoginOp, serveFillSecretOp } from "./ScreenTabExtras.ts";

const TAB_REF: AgentTabRef = { threadId: "thr-diag", tabId: "tab-1", generation: 1 };
const ORIGIN = "https://app.example.test";

const dispatched = (requestId: string): AutomationReceipt => ({ kind: "dispatched", requestId, ref: TAB_REF, at: 1_000 });

function makeStubPort(overrides: Partial<AutomationPort>): AutomationPort {
  return {
    tabStatus: async () => ({ url: `${ORIGIN}/login`, title: "Sign in", phase: "loaded" }),
    fillSecret: async (id: string) => dispatched(id),
    fillLogin: async (id: string) => ({ receipt: dispatched(id), delivery: "complete", filledFields: ["username", "password"] }),
    querySelector: async (_ref: AgentTabRef, selector: string) => ({ backendNodeId: selector.endsWith("nth=1") ? null : 42 }),
    actionProbe: async () => ({ url: `${ORIGIN}/login`, surfaceGeneration: 1 }),
    ...overrides,
  } as unknown as AutomationPort;
}

const input = (port: AutomationPort, id: string, request: Record<string, unknown>) => ({
  port, id, tabRef: TAB_REF, deadline: 100_000, now: () => 1_000, maxReplyBytes: 65_536,
  request: { origin: ORIGIN, target: { kind: "selector", selector: "#pw" }, ...request },
});

test("serveFillLoginOp NEVER auto-retries when origin changed between preflight and retry", async () => {
  let resolveCalls = 0;
  let statusCalls = 0;
  const port = makeStubPort({
    tabStatus: (async () => ({ url: ++statusCalls === 1 ? `${ORIGIN}/login` : "https://evil.example.test/phish", title: "Sign in", phase: "loaded" })) as unknown as AutomationPort["tabStatus"],
    querySelector: async () => { resolveCalls += 1; return { backendNodeId: null }; },
  });
  const outcome = await serveFillLoginOp(input(port, "req-origin-shift", { op: "fill_login", username: "user@example.test", password: "CANARY-PW-ORIGIN-SHIFT" }));
  assert.equal(outcome.kind, "refused");
  assert.equal(resolveCalls, 1);
  assert.equal(outcome.submission_diagnostics?.terminal_rejection, "request_origin");
  assert.ok(!JSON.stringify(outcome).includes("CANARY-PW-ORIGIN-SHIFT"));
});

test("serveFillSecretOp NEVER auto-retries after credential release or when tabStatus fails", async () => {
  let fillCalls = 0;
  const postRelease = await serveFillSecretOp(input(
    makeStubPort({ fillSecret: async () => { fillCalls += 1; return { kind: "refused", reason: "field_mismatch", nothingSent: true, message: "refused" }; } }),
    "req-post-release",
    { op: "fill_secret", value: "CANARY-PW-POST-RELEASE" },
  ));
  assert.equal(postRelease.kind, "refused");
  assert.equal(fillCalls, 1);
  assert.ok(!JSON.stringify(postRelease).includes("CANARY-PW-POST-RELEASE"));

  let resolveCalls = 0;
  let statusCalls = 0;
  const statusFail = await serveFillSecretOp(input(
    makeStubPort({
      tabStatus: (async () => ++statusCalls === 1 ? { url: `${ORIGIN}/login`, title: "Sign in", phase: "loaded" } : { kind: "refused", reason: "unavailable", nothingSent: true, message: "fail" }) as unknown as AutomationPort["tabStatus"],
      querySelector: async () => { resolveCalls += 1; return { backendNodeId: null }; },
    }),
    "req-status-fail",
    { op: "fill_secret", value: "CANARY-PW-STATUS-FAIL" },
  ));
  assert.equal(statusFail.kind, "refused");
  assert.equal(resolveCalls, 1);
  assert.equal(statusFail.submission_diagnostics?.terminal_rejection, "request_origin");
  assert.ok(!JSON.stringify(statusFail).includes("CANARY-PW-STATUS-FAIL"));
});
