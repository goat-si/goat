import "../app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { BoardDeliveryReceipt, BoardEvent, BoardMembership, ThreadCard } from "@goat2/contracts-rs";
import { applyHostThemeMode, __resetThemeStoreForTests } from "../hooks/useTheme";
import type { BoardHostClient } from "../features/board/boardClient.ts";
import { BoardOverview } from "./BoardOverview.tsx";

// The reported board (2026-12-18): ten blocked/ask posts from members that reported done and left, one live ask.
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BOARD_ID = "brd_owner_needs_you";
const EPOCH = "ep_needs_you";
const hex = (n: number) => n.toString(16).padStart(2, "0").repeat(16);
const member = (i: number, active: boolean, alias?: string): BoardMembership => ({
  memberId: "bmb_" + hex(i), threadKey: "thr_" + hex(i + 40), origin: i === 0 ? "owner" : "implicit_child",
  membershipGeneration: 1, joinedAtSeq: 1, active, lastReadSeq: 0, trustPartition: "personal", ...(alias ? { alias } : {}),
});
const OWNER = member(0, true);
const LIVE = member(1, true, "docs");
const GONE = Array.from({ length: 5 }, (_, i) => member(i + 2, false, i === 1 ? "release-bot" : undefined));
const MEMBERS = [OWNER, LIVE, ...GONE];
const CARDS: Readonly<Record<string, ThreadCard>> = {
  [OWNER.threadKey]: { id: OWNER.threadKey, title: "Board v2 coordinator", activeRunId: "run_1" } as ThreadCard,
  [LIVE.threadKey]: { id: LIVE.threadKey, title: "Docs pass" } as ThreadCard,
  [GONE[0]!.threadKey]: { id: GONE[0]!.threadKey, title: "Mobile Release Hermes proof" } as ThreadCard,
  [GONE[2]!.threadKey]: { id: GONE[2]!.threadKey, title: "Windows NTFS verification" } as ThreadCard,
};

let seq = 0;
const post = (author: BoardMembership, kind: BoardEvent["kind"], text: string): BoardEvent => {
  seq += 1;
  return { boardId: BOARD_ID, epoch: EPOCH, seq, eventId: "ev_" + seq, author: { kind: "member", memberId: author.memberId }, kind, text, to: [], rootEventId: "ev_" + seq, hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], provenance: { kind: "trusted" }, createdAt: "2026-12-18T01:00:00Z" };
};
const EVENTS: BoardEvent[] = [];
for (const [i, gone] of GONE.entries()) {
  EVENTS.push(post(gone, "blocked", "Lane " + (i + 1) + ": waiting on CI for the head commit."));
  EVENTS.push(post(gone, "ask", "Lane " + (i + 1) + ": merge now or wait for review?"));
  EVENTS.push(post(gone, "done", "Lane " + (i + 1) + ": done, PR opened."));
}
EVENTS.push(post(LIVE, "ask", "Should the docs mention the stale group?"));

function makeClient(): BoardHostClient {
  const resolved = new Map<string, BoardDeliveryReceipt>();
  const summary = { boardId: BOARD_ID, ownerThreadId: OWNER.threadKey, epoch: EPOCH, highWater: seq, retainedFromSeq: 1, activeMemberCount: 2, planRevision: 1, tombstoned: false, readOnly: false };
  const plan = { boardId: BOARD_ID, revision: 1, goal: { title: "Board v2 follow-ups", line: "Close the release lanes and clean up the board." },
    outcomes: Array.from({ length: 6 }, (_, i) => ({ id: "o" + i, text: "Lane " + (i + 1) + " merged" })) };
  const answer = (action: string, result: unknown) => ({ ok: true, value: { boardAction: { action, result } } });
  return {
    subscribe: () => () => {},
    getSnapshot: () => ({ connection: "open", state: { cards: CARDS } }),
    watchHostStatus: (cb: (status: Record<string, boolean>) => void) => { cb({ boardWs: true, boardWsV2: true, boardResolve: true }); return () => {}; },
    subscribeBoard: () => ({ answer: Promise.resolve({ ok: true, value: { boardSubscription: { boardId: BOARD_ID, summary, afterSeq: seq } } }), close: () => {} }),
    boardAction: async (action: { action: string; input?: { includeInactive?: boolean; eventId?: string } }) => {
      if (action.action === "read") return answer("read", { boardId: BOARD_ID, epoch: EPOCH, events: EVENTS, highWater: seq, retainedFromSeq: 1, nextAfterSeq: seq, more: false, resolvedReceipts: [...resolved.values()] });
      if (action.action === "members") return answer("members", { boardId: BOARD_ID, members: MEMBERS.filter(m => action.input?.includeInactive || m.active) });
      if (action.action === "channel") return answer("channel", { boardId: BOARD_ID, channelsRevision: 0, channels: [] });
      if (action.action === "ack") {
        const receipt = { eventId: action.input!.eventId!, memberId: OWNER.memberId, state: "resolved" as const, updatedAt: "2026-12-18T01:05:00Z" };
        resolved.set(receipt.eventId, receipt);
        return answer("ack", { receipt });
      }
      return answer(action.action, { plan });
    },
    command: vi.fn(),
    changeOrchestration: vi.fn(),
  } as unknown as BoardHostClient;
}

for (const theme of ["light", "dark"] as const) {
  it(`shows what still needs the person, names departed members and clears stale items (${theme})`, async () => {
    await page.viewport(580, 920);
    applyHostThemeMode(theme);
    const host = document.createElement("div");
    host.style.height = "920px";
    host.style.display = "flex";
    host.style.flexDirection = "column";
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<BoardOverview client={makeClient()} threadId={OWNER.threadKey} visible onOpenThread={vi.fn()} />));
      await expect.poll(() => host.querySelector("[data-board-summary-strip]")).not.toBeNull();
      await document.fonts.ready;
      await page.screenshot({ path: `../../../../.vitest/board/needs-you-after-${theme}.png` });

      // Only the live ask counts; ten stale items fold behind one group.
      const strip = host.querySelector("[data-board-summary-strip]")!;
      expect(strip.textContent).toContain("Needs you 1");
      expect(host.querySelectorAll("[data-board-attention-item]")).toHaveLength(1);
      expect(host.querySelector("[data-board-attention-stale-toggle]")?.textContent).toContain("Left or finished · 10");
      // Departed members keep a readable name; no raw bmb_ hash and no Quick steer for them.
      await act(async () => host.querySelector<HTMLButtonElement>("[data-board-attention-stale-toggle]")!.click());
      const attention = host.querySelector("[data-board-attention]")!;
      expect(attention.textContent).toContain("Mobile Release Hermes proof");
      expect(attention.textContent).toContain("@release-bot");
      expect(attention.textContent).not.toMatch(/bmb_[0-9a-f]{20,}/);
      expect(host.querySelectorAll("[data-board-attention] [data-board-steer-open]")).toHaveLength(1);
      await page.screenshot({ path: `../../../../.vitest/board/needs-you-after-stale-${theme}.png` });

      // One click clears every stale item; the live one resolves on its own button.
      await act(async () => host.querySelector<HTMLButtonElement>("[data-board-clear-stale]")!.click());
      await expect.poll(() => host.querySelector("[data-board-attention-stale-group]")).toBeNull();
      await act(async () => host.querySelector<HTMLButtonElement>("[data-board-attention] [data-board-resolve]")!.click());
      await expect.poll(() => host.querySelector("[data-board-attention] [data-board-calm]")).not.toBeNull();
      expect(host.querySelector("[data-board-summary-strip]")?.textContent).not.toContain("Needs you");
    } finally {
      await act(async () => root.unmount());
      host.remove();
      __resetThemeStoreForTests();
    }
  });
}
