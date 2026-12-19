// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  decideConnectorApproval,
  revokeBotReadOnlyAllow,
  setConnectorDefaultWriteTier,
  setConnectorToolTier,
} from "./connectorsStore.ts";

vi.mock("../../hosted/hostedHttp.ts", () => ({ hostedHttp: () => null }));
vi.mock("../../host/hostHttpBase.ts", () => ({ hostAuthToken: () => null, hostHttpBase: () => null }));

function refuse(message = "The host refused this choice.") {
  return new Response(JSON.stringify({ code: "forbidden_choice", message }), {
    status: 400,
    headers: { "content-type": "application/json" },
  });
}

describe("connector tool policy mutations", () => {
  afterEach(() => vi.restoreAllMocks());

  it("posts tool tiers, default write policy, bot-allow revocation and approval scopes", async () => {
    const fetchMock = vi.spyOn(globalThis, "fetch").mockImplementation(async () => refuse());
    const calls = [
      {
        path: "/api/connectors/tool-tiers",
        body: { connectorId: "gmail", toolName: "create_draft", tier: "needs_approval" },
        run: () =>
          setConnectorToolTier(null, {
            connectorId: "gmail",
            toolName: "create_draft",
            tier: "needs_approval",
          }),
      },
      {
        path: "/api/connectors/default-write-tier",
        body: { tier: "auto_review" },
        run: () => setConnectorDefaultWriteTier(null, "auto_review"),
      },
      {
        path: "/api/connectors/bot-readonly-allows/revoke",
        body: { botId: "bot-1", connectorId: "gmail", accountId: "work", toolName: "list_messages" },
        run: () =>
          revokeBotReadOnlyAllow(null, {
            botId: "bot-1",
            connectorId: "gmail",
            accountId: "work",
            toolName: "list_messages",
          }),
      },
      {
        path: "/api/connectors/approvals/approve",
        body: {
          approvalId: "approval-1",
          approvalHash: "sha256:abc",
          approve: true,
          scope: "standing_grant_exact",
        },
        run: () =>
          decideConnectorApproval(null, {
            approvalId: "approval-1",
            approvalHash: "sha256:abc",
            approve: true,
            scope: "standing_grant_exact",
          }),
      },
    ];
    for (const [index, call] of calls.entries()) {
      const outcome = await call.run();
      expect(outcome).toEqual({
        ok: false,
        code: "forbidden_choice",
        message: "The host refused this choice.",
      });
      const [url, init] = fetchMock.mock.calls[index] ?? [];
      expect(String(url)).toContain(call.path);
      expect(init?.method).toBe("POST");
      expect(JSON.parse(String(init?.body))).toEqual(call.body);
    }
  });

  it("omits scope for existing install and draft approvals", async () => {
    const fetchMock = vi.spyOn(globalThis, "fetch").mockImplementation(async () => refuse());
    await decideConnectorApproval(null, {
      approvalId: "approval-2",
      approvalHash: "sha256:def",
      approve: false,
    });
    expect(JSON.parse(String(fetchMock.mock.calls[0]?.[1]?.body))).toEqual({
      approvalId: "approval-2",
      approvalHash: "sha256:def",
      approve: false,
    });
  });
});
