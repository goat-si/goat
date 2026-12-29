import assert from "node:assert/strict";
import test from "node:test";
import type { AgentTabRef, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";
import { serveFillLoginOp, serveFillSecretOp } from "./ScreenTabExtras.ts";

const TAB_REF: AgentTabRef = { threadId: "thr-diag", tabId: "tab-1", generation: 1 };
const ORIGIN = "https://app.example.test";

const dispatched = (requestId: string): AutomationReceipt => ({
  kind: "dispatched",
  requestId,
  ref: TAB_REF,
  at: 1_000,
});

function makeStubPort(overrides: Partial<AutomationPort>): AutomationPort {
  return {
    tabStatus: async () => ({ url: `${ORIGIN}/login`, title: "Sign in", phase: "loaded" }),
    fillSecret: async (id: string) => dispatched(id),
    fillLogin: async (id: string) => ({
      receipt: dispatched(id),
      delivery: "complete",
      filledFields: ["username", "password"],
    }),
    querySelector: async () => ({ backendNodeId: 42 }),
    actionProbe: async () => ({ url: `${ORIGIN}/login`, surfaceGeneration: 1 }),
    ...overrides,
  } as unknown as AutomationPort;
}

const input = (port: AutomationPort, id: string, request: Record<string, unknown>) => ({
  port, id, tabRef: TAB_REF, deadline: 100_000, now: () => 1_000, maxReplyBytes: 65_536,
  request: { origin: ORIGIN, target: { kind: "selector", selector: "#pw" }, ...request },
});

test("serveFillSecretOp retries at most once with fresh element indices on pre-release locator_error", async () => {
  let resolveCalls = 0;
  let fillCalls = 0;
  const resolvedIds: number[] = [];
  const port = makeStubPort({
    querySelector: async () => {
      resolveCalls += 1;
      if (resolveCalls === 1) {
        return { backendNodeId: null };
      }
      return { backendNodeId: 99 };
    },
    fillSecret: async (id, _tab, target) => {
      fillCalls += 1;
      if (target.backendNodeId !== undefined) resolvedIds.push(target.backendNodeId);
      return dispatched(id);
    },
  });

  const outcome = await serveFillSecretOp(input(port, "req-retry-1", {
    op: "fill_secret",
    value: "CANARY-PW-RETRY-991",
    submissionMode: "private",
  }));

  assert.equal(outcome.kind, "ok");
  assert.equal(resolveCalls, 2);
  assert.equal(fillCalls, 1);
  assert.deepEqual(resolvedIds, [99]);
  assert.ok(!JSON.stringify(outcome).includes("CANARY-PW-RETRY-991"));
  assert.equal(outcome.submission_diagnostics?.schema_version, 1);
  assert.equal(outcome.submission_diagnostics?.request_id, "req-retry-1");
  assert.equal(outcome.submission_diagnostics?.submission_mode, "private");
  assert.ok(
    outcome.submission_diagnostics?.attempt_events.some(
      (ev) => ev.outcome === "retry_scheduled" && ev.locator_error?.reason === "element_not_found",
    ),
  );
});

test("serveFillSecretOp stops after 1 retry when locator_error persists and returns granular locator_error", async () => {
  let resolveCalls = 0;
  let fillCalls = 0;
  const port = makeStubPort({
    querySelector: async () => {
      resolveCalls += 1;
      return { backendNodeId: null };
    },
    fillSecret: async (id) => {
      fillCalls += 1;
      return dispatched(id);
    },
  });

  const outcome = await serveFillSecretOp(input(port, "req-retry-exhaust", {
    op: "fill_secret",
    value: "CANARY-PW-EXHAUST-222",
    target: { kind: "selector", selector: "#missing" },
  }));

  assert.equal(outcome.kind, "refused");
  assert.equal(resolveCalls, 2, "must allow at most 1 automatic retry");
  assert.equal(fillCalls, 0, "credential must never be released when locator fails");
  assert.deepEqual(outcome.locator_error, { reason: "element_not_found" });
  assert.equal(outcome.submission_diagnostics?.schema_version, 1);
  assert.ok(!JSON.stringify(outcome).includes("CANARY-PW-EXHAUST-222"));
});

test("serveFillLoginOp NEVER auto-retries when origin changed between preflight and retry", async () => {
  let resolveCalls = 0;
  let statusCalls = 0;
  const port = makeStubPort({
    tabStatus: (async () => {
      statusCalls += 1;
      return {
        url: statusCalls === 1 ? `${ORIGIN}/login` : "https://evil.example.test/phish",
        title: "Sign in",
        phase: "loaded",
      };
    }) as unknown as AutomationPort["tabStatus"],
    querySelector: async () => {
      resolveCalls += 1;
      return { backendNodeId: null };
    },
  });

  const outcome = await serveFillLoginOp(input(port, "req-origin-shift", {
    op: "fill_login",
    username: "user@example.test",
    password: "CANARY-PW-ORIGIN-SHIFT",
  }));

  assert.equal(outcome.kind, "refused");
  assert.equal(resolveCalls, 1, "must never retry after origin_changed");
  assert.equal(outcome.submission_diagnostics?.terminal_rejection, "request_origin");
  assert.ok(!JSON.stringify(outcome).includes("CANARY-PW-ORIGIN-SHIFT"));
});

test("serveFillSecretOp NEVER auto-retries after credential release / submit_started", async () => {
  let fillCalls = 0;
  const port = makeStubPort({
    fillSecret: async () => {
      fillCalls += 1;
      return { kind: "refused", reason: "field_mismatch", nothingSent: true, message: "refused" };
    },
  });

  const outcome = await serveFillSecretOp(input(port, "req-post-release", {
    op: "fill_secret",
    value: "CANARY-PW-POST-RELEASE",
  }));

  assert.equal(outcome.kind, "refused");
  assert.equal(fillCalls, 1, "must never auto-retry once credential fill was dispatched");
  assert.equal(outcome.submission_diagnostics?.schema_version, 1);
  assert.ok(!JSON.stringify(outcome).includes("CANARY-PW-POST-RELEASE"));
});

test("serveFillSecretOp fails closed when tabStatus refuses (never retries without verified origin)", async () => {
  let resolveCalls = 0;
  let statusCalls = 0;
  const port = makeStubPort({
    tabStatus: (async () => {
      statusCalls += 1;
      if (statusCalls === 1) {
        return { url: `${ORIGIN}/login`, title: "Sign in", phase: "loaded" };
      }
      return { kind: "refused", reason: "unavailable", nothingSent: true, message: "status failed" };
    }) as unknown as AutomationPort["tabStatus"],
    querySelector: async () => {
      resolveCalls += 1;
      return { backendNodeId: null };
    },
  });

  const outcome = await serveFillSecretOp(input(port, "req-status-fail", {
    op: "fill_secret",
    value: "CANARY-PW-STATUS-FAIL",
  }));

  assert.equal(outcome.kind, "refused");
  assert.equal(resolveCalls, 1, "must fail closed and never retry when tabStatus fails");
  assert.equal(outcome.submission_diagnostics?.terminal_rejection, "request_origin");
  assert.ok(!JSON.stringify(outcome).includes("CANARY-PW-STATUS-FAIL"));
});

test("serveFillSecretOp does not blindly retry a bare ref target with unchanged backendNodeId", async () => {
  let fillCalls = 0;
  const port = makeStubPort({
    fillSecret: async () => {
      fillCalls += 1;
      return { kind: "refused", reason: "field_mismatch", nothingSent: true, message: "stale" };
    },
  });

  const outcome = await serveFillSecretOp(input(port, "req-bare-ref", {
    op: "fill_secret",
    value: "CANARY-PW-BARE-REF",
    target: { kind: "ref", elementRef: { backendNodeId: 10 } },
  }));

  assert.equal(outcome.kind, "refused");
  assert.equal(fillCalls, 1, "bare ref target must never auto-retry unchanged node id");
  assert.ok(!JSON.stringify(outcome).includes("CANARY-PW-BARE-REF"));
});
