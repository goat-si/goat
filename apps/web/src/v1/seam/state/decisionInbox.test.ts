import { describe, expect, it } from "vitest";
// Lane F (mesh-30 return gate, PRD perf.md #14): the inbox builds v1 thread shells only for what it can show.
import { blankCard } from "../../../host/fakeHost.ts";
import type { ThreadCard } from "../../../host/wire.ts";
import { inboxShellIds } from "./decisionInbox";
import { threadKey } from "../../../host/threadIdentity.ts";

const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard =>
  ({ ...blankCard(id, "user", id, "2026-11-30T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/w" }), cardSeq: 1, ...patch });

describe("inboxShellIds", () => {
  it("keeps a remote request and its parent separate from local cards with the same ids", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const remoteParent = card("root", { machine });
    const remoteChild = card("ask", { machine, openAsks: 1, parent: { threadId: "root" } as ThreadCard["parent"] });
    const cards = { root: card("root"), ask: card("ask"), [threadKey("root", machine)]: remoteParent, [threadKey("ask", machine)]: remoteChild };
    expect([...inboxShellIds(cards)].sort()).toEqual([threadKey("ask", machine), threadKey("root", machine)].sort());
  });
  it("takes every card waiting on the person and its launcher chain, and nothing else", () => {
    const cards: Record<string, ThreadCard> = {};
    for (let i = 0; i < 10_000; i++) cards["t" + i] = card("t" + i, { status: i % 2 ? "running" : "idle" });
    cards["root"] = card("root");
    cards["mid"] = card("mid", { parent: { threadId: "root" } as ThreadCard["parent"] });
    cards["ask"] = card("ask", { status: "needs_you", needsYou: { kind: "question", summary: "?" } as ThreadCard["needsYou"], parent: { threadId: "mid" } as ThreadCard["parent"] });
    cards["resend"] = card("resend", { openResends: 1 });
    cards["limit"] = card("limit", { status: "needs_you", needsYou: { kind: "usage_limit", summary: "limit" } as ThreadCard["needsYou"] });
    expect([...inboxShellIds(cards)].sort()).toEqual(["ask", "mid", "resend", "root"]);
  });
});
