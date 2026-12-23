import type { DecisionItem as HostDecisionItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import type { Goat2OpenRequest } from "../dock/requests.ts";
import type { DecisionItem } from "../lib/decisionInboxAtoms";
import { liveRequestForItem, type InboxItemMeta } from "./inboxModel.ts";

const open = (requestId: string, kind: string, summary: string) => ({ requestId, kind, summary }) as unknown as Goat2OpenRequest;
const item = { kind: "user_input" } as unknown as DecisionItem;
const meta = (hostItem: Partial<HostDecisionItem>, requestId = "pending:t:remote-peer-question"): InboxItemMeta => ({
  threadId: "t",
  requestId,
  machine: { nodeId: "peer", name: "Peer" },
  hostItem: hostItem as HostDecisionItem,
  truncated: true,
});

describe("the thread's request behind another machine's summary", () => {
  const requests = [open("a", "question", "Which region should the new cluster run in?"), open("b", "question", "Which name?"), open("c", "approval", "Run it?")];

  it("finds the request whose long summary the host cut", () => {
    expect(liveRequestForItem(item, meta({ kind: "question", title: "Which region should the…" }), requests)?.requestId).toBe("a");
  });

  it("keeps the request on screen, and takes the newest of the kind without the same words", () => {
    expect(liveRequestForItem(item, meta({ kind: "question", title: "Which name?" }), requests, "a")?.requestId).toBe("a");
    expect(liveRequestForItem(item, meta({ kind: "question", title: "Else" }), requests)?.requestId).toBe("b");
  });

  it("never replaces a request the host names", () => {
    const named = { kind: "question", title: "Which name?", dock: { threadId: "t", requestId: "gone" } } as Partial<HostDecisionItem>;
    expect(liveRequestForItem(item, meta(named, "gone"), requests)).toBeNull();
    expect(liveRequestForItem(item, meta(named, "a"), requests)?.requestId).toBe("a");
  });

  it("does not take one unknown kind for another", () => {
    const newer = [open("x", "newer_kind", "Do it")];
    expect(liveRequestForItem(item, meta({ kind: "newer_kind", title: "Do it" } as Partial<HostDecisionItem>), newer)?.requestId).toBe("x");
    expect(liveRequestForItem(item, meta({ kind: "other_kind", title: "Do it" } as Partial<HostDecisionItem>), newer)).toBeNull();
  });
});
