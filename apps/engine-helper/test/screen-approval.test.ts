import test from "node:test";
import assert from "node:assert/strict";
import type { PermissionRequest as OpenCode1PermissionRequest } from "@opencode-ai/sdk/v2";
import type { PermissionRequest as OpenCode2PermissionRequest } from "@opencode/client";
import { formatOpenCodeApproval } from "../src/engines/opencode/session.ts";
import { formatOpenCode2Approval } from "../src/engines/opencode2/session.ts";
import { goatMcpServerName, permissionReply, sessionRules, type Rule } from "../src/engines/opencode2/permissions.ts";
import { formatMuseApproval } from "../src/engines/muse/index.ts";

function effect(rules: ReadonlyArray<Rule>, action: string, resource = "*") {
  const matches = (pattern: string, value: string) =>
    new RegExp(`^${pattern.split("*").map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join(".*")}$`).test(value);
  return rules.filter((r) => matches(r.action, action) && matches(r.resource, resource)).at(-1)?.effect;
}

test("OpenCode 1.x approval formatting identifies and scrubs GOAT screen calls", () => {
  const direct: OpenCode1PermissionRequest = {
    id: "perm-1",
    sessionID: "s1",
    permission: "goat_goat_screen_run",
    patterns: ["*"],
    metadata: { code: "SOURCE_CANARY", invocationToken: "TOKEN_CANARY" },
    always: ["*"],
    tool: { messageID: "m1", callID: "call-screen-1" },
  };
  const formattedDirect = formatOpenCodeApproval(direct);
  assert.equal(formattedDirect.isScreen, true);
  assert.equal(formattedDirect.nonCacheable, true);
  assert.equal(formattedDirect.summary, "Screen tool");
  assert.equal(formattedDirect.prompt, "Screen tool");
  assert.equal(formattedDirect.reason, "Tool: goat.goat_screen_run; call call-screen-1");
  assert.ok(!JSON.stringify(formattedDirect).includes("SOURCE_CANARY"));
  assert.ok(!JSON.stringify(formattedDirect).includes("TOKEN_CANARY"));

  const viaGoatCall: OpenCode1PermissionRequest = {
    id: "perm-2",
    sessionID: "s1",
    permission: "goat_goat_call",
    patterns: [],
    metadata: { path: "screen.run", args: { code: "SOURCE_CANARY_2", invocationToken: "TOKEN_CANARY_2" } },
    always: [],
    tool: { messageID: "m1", callID: "call-screen-2" },
  };
  const formattedViaCall = formatOpenCodeApproval(viaGoatCall);
  assert.equal(formattedViaCall.isScreen, true);
  assert.equal(formattedViaCall.nonCacheable, true);
  assert.equal(formattedViaCall.prompt, "Screen tool");
  assert.equal(formattedViaCall.reason, "Tool: goat.goat_call (screen.run); call call-screen-2");
  assert.ok(!JSON.stringify(formattedViaCall).includes("SOURCE_CANARY_2"));
  assert.ok(!JSON.stringify(formattedViaCall).includes("TOKEN_CANARY_2"));

  // P1-2: harmless or input-less goat_call must still be nonCacheable so "Accept for session"
  // never caches the whole goat_goat_call tool and silently allows later screen.run calls.
  const harmlessGoatCall: OpenCode1PermissionRequest = {
    id: "perm-2b",
    sessionID: "s1",
    permission: "goat_goat_call",
    patterns: [],
    metadata: { path: "thread.read" },
    always: ["*"],
    tool: { messageID: "m1", callID: "call-read-1" },
  };
  const formattedHarmless = formatOpenCodeApproval(harmlessGoatCall);
  assert.equal(formattedHarmless.isScreen, false);
  assert.equal(formattedHarmless.nonCacheable, true);

  const ordinary: OpenCode1PermissionRequest = {
    id: "perm-3",
    sessionID: "s1",
    permission: "bash",
    patterns: ["git status"],
    metadata: { toolName: "bash" },
    always: [],
    tool: { messageID: "m1", callID: "call-bash-1" },
  };
  const formattedOrdinary = formatOpenCodeApproval(ordinary);
  assert.equal(formattedOrdinary.isScreen, false);
  assert.equal(formattedOrdinary.nonCacheable, false);
  assert.equal(formattedOrdinary.prompt, "OpenCode bash approval");
  assert.equal(formattedOrdinary.reason, "Tool: bash; call call-bash-1");
});

test("OpenCode 2 sessionRules ask for goat_screen_run and goat_call outside full-access and never persist grants", () => {
  const goat = goatMcpServerName("thread-screen");
  for (const mode of ["approval-required", "auto", "auto-accept-edits"] as const) {
    const rules = sessionRules({ runtimeMode: mode }, [], [], { goat, cua: null }, false);
    assert.equal(effect(rules, `${goat}_goat_screen_run`), "ask", `${mode}: screen tool must ask`);
    assert.equal(effect(rules, `${goat}_goat_call`), "ask", `${mode}: goat_call dispatcher must ask`);
    assert.equal(effect(rules, `${goat}_goat_describe`), "allow", `${mode}: other goat tools stay allow`);
    assert.equal(effect(rules, "goat-other_goat_screen_run"), "deny", `${mode}: other thread goat denied`);
  }
  const fullRules = sessionRules({ runtimeMode: "full-access" }, [], [], { goat, cua: null }, false);
  assert.equal(effect(fullRules, `${goat}_goat_screen_run`), "allow");
  assert.equal(effect(fullRules, `${goat}_goat_call`), "allow");

  for (const action of [
    "goat_screen_run",
    `${goat}_goat_screen_run`,
    "goat.goat_screen_run",
    "goat/goat_screen_run",
    "goat_call",
    `${goat}_goat_call`,
    "goat.goat_call",
    "goat/goat_call",
    `${goat}_goat_run`,
    "goat.goat_run",
    `${goat}_goat_code_run`,
    "goat/goat_code_run",
  ]) {
    const req: OpenCode2PermissionRequest = {
      id: "p-screen",
      sessionID: "s1",
      action,
      resources: ["*"],
      save: ["*"],
    };
    const resSession = permissionReply(req, "acceptForSession", []);
    assert.equal(resSession.reply.decision, "once");
    assert.deepEqual(resSession.grants, [], `${action} acceptForSession must not cache grants`);
    const resAlways = permissionReply(req, "acceptAlways", []);
    assert.equal(resAlways.reply.decision, "once");
    assert.deepEqual(resAlways.grants, [], `${action} acceptAlways must not cache grants`);
  }

  // P2-8: generic action="mcp" with nonCacheable=true from formatOpenCode2Approval must also refuse grant caching.
  const mcpReq: OpenCode2PermissionRequest = {
    id: "p-mcp",
    sessionID: "s1",
    action: "mcp",
    resources: ["*"],
    save: ["*"],
  };
  const mcpSession = permissionReply(mcpReq, "acceptForSession", [], true);
  assert.equal(mcpSession.reply.decision, "once");
  assert.deepEqual(mcpSession.grants, []);
  const mcpAlways = permissionReply(mcpReq, "acceptAlways", [], true);
  assert.equal(mcpAlways.reply.decision, "once");
  assert.deepEqual(mcpAlways.grants, []);
});

test("OpenCode 2 openPermission formatting identifies and scrubs screen tool calls", () => {
  const goat = goatMcpServerName("thread-screen");
  const directReq: OpenCode2PermissionRequest = {
    id: "p1",
    sessionID: "s1",
    action: `${goat}_goat_screen_run`,
    resources: ["*"],
    source: { type: "tool", id: "tool-screen-1", messageID: "m1" },
    metadata: { code: "SOURCE_CANARY", invocationToken: "TOKEN_CANARY" },
  };
  const direct = formatOpenCode2Approval(
    directReq,
    { name: `${goat}_goat_screen_run`, input: { code: "SOURCE_CANARY" } },
    goat,
  );
  assert.equal(direct.isScreen, true);
  assert.equal(direct.prompt, "Screen tool");
  assert.equal(direct.reason, "Tool: goat.goat_screen_run; call tool-screen-1");
  assert.ok(!JSON.stringify(direct).includes("SOURCE_CANARY"));
  assert.ok(!JSON.stringify(direct).includes("TOKEN_CANARY"));

  const viaCallReq: OpenCode2PermissionRequest = {
    id: "p2",
    sessionID: "s1",
    action: `${goat}_goat_call`,
    resources: ["*"],
    source: { type: "tool", id: "tool-screen-2", messageID: "m1" },
  };
  const viaCall = formatOpenCode2Approval(
    viaCallReq,
    { name: `${goat}_goat_call`, input: { path: "screen.run", args: { code: "SOURCE_CANARY_2" } } },
    goat,
  );
  assert.equal(viaCall.isScreen, true);
  assert.equal(viaCall.prompt, "Screen tool");
  assert.equal(viaCall.reason, "Tool: goat.goat_call (screen.run); call tool-screen-2");
  assert.ok(!JSON.stringify(viaCall).includes("SOURCE_CANARY_2"));

  const ordinary = formatOpenCode2Approval(
    { id: "p3", sessionID: "s1", action: "shell", resources: ["*"], source: { type: "tool", id: "tool-bash-1", messageID: "m1" } },
    { name: "bash", input: { command: "ls" } },
    goat,
  );
  assert.equal(ordinary.isScreen, false);
  assert.equal(ordinary.prompt, "OpenCode bash approval");
  assert.equal(ordinary.reason, "Tool: bash; call tool-bash-1");
});

test("Muse approval formatting identifies and scrubs GOAT screen calls and names other GOAT MCP tools", () => {
  const direct = formatMuseApproval(
    {
      approvalId: "a1",
      toolCallId: "muse-call-1",
      toolName: "mcp__goat__goat_screen_run",
      subject: {
        kind: "mcpTool",
        command: "SOURCE_CANARY",
        target: "goat_screen_run",
        input: { code: "SOURCE_CANARY", invocationToken: "TOKEN_CANARY" },
      },
    },
    "a1",
  );
  assert.equal(direct.isScreen, true);
  assert.equal(direct.prompt, "Screen tool");
  assert.equal(direct.reason, "Tool: goat.goat_screen_run; call muse-call-1");
  assert.ok(!JSON.stringify(direct).includes("SOURCE_CANARY"));
  assert.ok(!JSON.stringify(direct).includes("TOKEN_CANARY"));

  const viaCall = formatMuseApproval(
    {
      approvalId: "a2",
      toolName: "goat_call",
      subject: {
        target: "screen.run",
        input: { path: "screen.run", args: { code: "SOURCE_CANARY_2" } },
      },
    },
    "a2",
  );
  assert.equal(viaCall.isScreen, true);
  assert.equal(viaCall.prompt, "Screen tool");
  assert.equal(viaCall.reason, "Tool: goat.goat_call (screen.run); call a2");
  assert.ok(!JSON.stringify(viaCall).includes("SOURCE_CANARY_2"));

  const harmlessCall = formatMuseApproval(
    {
      approvalId: "a2b",
      toolName: "mcp__goat__goat_call",
      subject: {
        input: { path: "thread.read" },
      },
    },
    "a2b",
  );
  assert.equal(harmlessCall.isScreen, false);
  assert.equal(harmlessCall.nonCacheable, true);

  const otherGoat = formatMuseApproval(
    {
      approvalId: "a3",
      toolName: "mcp__goat__thread_send",
      subject: { target: "mcp__goat__thread_send" },
    },
    "a3",
  );
  assert.equal(otherGoat.isScreen, false);
  assert.equal(otherGoat.nonCacheable, false);
  assert.equal(otherGoat.prompt, "mcp__goat__thread_send");
  assert.equal(otherGoat.reason, "Tool: goat.thread_send; call a3");

  const shell = formatMuseApproval(
    {
      approvalId: "a4",
      subject: { kind: "shell", command: "git status" },
    },
    "a4",
  );
  assert.equal(shell.isScreen, false);
  assert.equal(shell.nonCacheable, false);
  assert.equal(shell.prompt, "git status");
  assert.equal(shell.reason, undefined);
});
