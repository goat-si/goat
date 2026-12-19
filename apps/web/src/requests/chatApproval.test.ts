import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import type { RequestOpened } from "../host/wire.ts";
import {
  chatApprovalTarget,
  classifyChatApproval,
  computeChatApprovalBinding,
  normalizeChatApprovalText,
} from "./chatApproval.ts";

function request(overrides: Partial<RequestOpened> = {}): RequestOpened {
  return {
    requestId: "req-approval",
    runId: "run-1",
    itemId: "item-1",
    kind: "approval",
    summary: "Run the tests?",
    context: "The working tree is clean.",
    openedAt: "2026-12-18T10:20:30.987Z",
    expiresAt: "2026-12-18T10:30:30.500Z",
    ...overrides,
  };
}

describe("chat approval words", () => {
  it.each([
    ["yes", "accept"],
    ["Y", "accept"],
    ["yep!", "accept"],
    ["approve.", "accept"],
    ["Approved!!", "accept"],
    ["Yes!", "accept"],
    [" 승인. ", "accept"],
    ["허용", "accept"],
    ["응!", "accept"],
    ["ㅇㅇ", "accept"],
    ["no", "decline"],
    ["N!", "decline"],
    ["deny.", "decline"],
    ["reject", "decline"],
    ["거절!", "decline"],
    ["취소", "decline"],
    ["yes?", null],
    ["yes please", null],
    ["not yes", null],
    ["승인해줘", null],
    ["", null],
  ])("classifies %j exactly", (text, expected) => {
    expect(classifyChatApproval(text)).toBe(expected);
  });

  it("normalizes trailing punctuation and case without accepting internal whitespace", () => {
    expect(normalizeChatApprovalText("  YES!! ")).toBe("yes");
    expect(normalizeChatApprovalText("yes !")).toBe("yes");
  });
});

describe("chatApprovalTarget", () => {
  it("accepts one dated plain approval, including a code-cell approval", () => {
    expect(chatApprovalTarget([request()])?.requestId).toBe("req-approval");
    expect(
      chatApprovalTarget([
        request({
          codeCellApproval: {
            cellId: "cell-1",
            lineageId: "lineage-1",
            blockedStep: 1,
            blockedPath: "tool.call",
          },
        }),
      ])?.requestId,
    ).toBe("req-approval");
  });

  it("counts every open request before filtering and rejects ineligible cards", () => {
    expect(chatApprovalTarget([])).toBeNull();
    expect(chatApprovalTarget([request(), request({ requestId: "req-2" })])).toBeNull();
    expect(chatApprovalTarget([request({ kind: "question" })])).toBeNull();
    expect(chatApprovalTarget([request({ kind: "secret" })])).toBeNull();
    expect(chatApprovalTarget([request({ openedAt: null })])).toBeNull();
    expect(
      chatApprovalTarget([request({ computerUseApp: { app: "GOAT" } })]),
    ).toBeNull();
  });
});

describe("computeChatApprovalBinding", () => {
  it("matches the host's canonical hash and timestamps", async () => {
    const target = request();
    const canonical = JSON.stringify([
      target.requestId,
      target.kind,
      target.summary,
      target.context ?? "",
      target.itemId ?? "",
      target.expiresAt ?? "",
    ]);
    const expectedHash = `sha256:${createHash("sha256").update(canonical, "utf8").digest("hex")}`;
    await expect(computeChatApprovalBinding(target)).resolves.toEqual({
      requestId: "req-approval",
      approvalContentHash: expectedHash,
      cardRevision: Math.floor(Date.parse("2026-12-18T10:20:30.987Z")),
      expiresAtMs: Math.floor(Date.parse("2026-12-18T10:30:30.500Z")),
    });
  });

  it("uses the ten-minute window when the card has no explicit expiry", async () => {
    const { context: _context, expiresAt: _expiresAt, ...rest } = request({ itemId: null });
    const target: RequestOpened = rest;
    const binding = await computeChatApprovalBinding(target);
    expect(binding.expiresAtMs).toBe(binding.cardRevision + 600000);
  });
});
