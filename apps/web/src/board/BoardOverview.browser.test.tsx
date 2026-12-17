import "../app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { BoardEvent, BoardMembership, ThreadCard } from "@goat2/contracts-rs";
import { applyHostThemeMode, __resetThemeStoreForTests } from "../hooks/useTheme";
import type { BoardHostClient } from "../features/board/boardClient.ts";
import { BoardOverview } from "./BoardOverview.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BOARD_ID = "brd_owner_visual";
const EPOCH = "ep_visual";

const MEMBERS: readonly BoardMembership[] = [
  { memberId: "m_owner", threadKey: "owner_visual", origin: "owner", membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 83, trustPartition: "personal" },
  { memberId: "m_ocx", threadKey: "thr_04b140785ffd0b0d1d4732d02f274a64", origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: 2, active: true, lastReadSeq: 83, trustPartition: "personal" },
  { memberId: "m_cli", alias: "release-bot", hostName: "linux-build", channels: ["release"], threadKey: "thr_815d809ac68db4d3693c64a3bcf04f27", origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: 3, active: true, lastReadSeq: 64, trustPartition: "personal" },
  { memberId: "m_mob", threadKey: "thr_0f479dbb8960c7150b649ca0d7f1f994", origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: 4, active: true, lastReadSeq: 35, trustPartition: "personal" },
  { memberId: "m_win", threadKey: "thr_718f7de4ce409eed2c2af878e5213413", origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: 5, active: true, lastReadSeq: 24, trustPartition: "personal" },
];

const CARDS: Readonly<Record<string, ThreadCard>> = {
  owner_visual: { id: "owner_visual", title: "GOAT 2 Release Coordinator" } as ThreadCard,
  "lidge:thr_815d809ac68db4d3693c64a3bcf04f27": { id: "thr_815d809ac68db4d3693c64a3bcf04f27", title: "ALL-CLI PATH/Shim Hardening", activeRunId: "run_live_1" } as ThreadCard,
  "lidge:thr_0f479dbb8960c7150b649ca0d7f1f994": { id: "thr_0f479dbb8960c7150b649ca0d7f1f994", title: "Mobile New Thread No-Project" } as ThreadCard,
};

function makeEvent(seq: number, memberId: string, kind: BoardEvent["kind"], text: string, urgent = false): BoardEvent {
  return {
    boardId: BOARD_ID,
    epoch: EPOCH,
    seq,
    eventId: `ev_${seq}`,
    author: { kind: "member", memberId },
    kind,
    text,
    to: [],
    rootEventId: `ev_${seq}`,
    hop: 0,
    membershipGeneration: 1,
    urgent,
    attachmentIds: [],
    provenance: { kind: "trusted" },
    createdAt: "2026-12-16T08:15:00Z",
  };
}

const EVENTS: readonly BoardEvent[] = [
  makeEvent(24, "m_win", "blocked", "PR #6139 Windows 11 NTFS verification waiting on detached host lock."),
  makeEvent(35, "m_mob", "done", "DONE (draft, not merged): PR #6142 ready for iOS Simulator Release Hermes proof.", true),
  makeEvent(43, "m_ocx", "blocked", "Lane A (#9723): test 3/5 FAILED on head f7a7f208."),
  makeEvent(50, "m_ocx", "blocked", "Lane B (#9725): enforce-target FAILED missing UI screenshot."),
  makeEvent(55, "m_ocx", "blocked", "Lane B (#9725): CI has import-cycle and Spanish docs failures."),
  makeEvent(60, "m_ocx", "blocked", "Lane A (#9723): Catalog async contracts deterministic regression."),
  { channel: "release", ...makeEvent(64, "m_cli", "blocked", "PR #6148 waiting on external CI for head a952d4f4. Local 3,179 tests pass.") },
  makeEvent(82, "m_ocx", "blocked", "Lane A (#9723): CI 37/37 green, holding for CodeRabbit Major findings."),
  makeEvent(83, "m_ocx", "blocked", "Lane A (#9723 @f8c61744): signal-only stop confirmed; waiting on port-reclaim retry."),
  makeEvent(84, "m_owner", "progress", "Merged #6142, #6147, #6148 and #6149 into goat2 after #83 review."),
];

function makeClient(): BoardHostClient {
  const summary = {
    boardId: BOARD_ID,
    ownerThreadId: "owner_visual",
    epoch: EPOCH,
    highWater: 84,
    retainedFromSeq: 1,
    activeMemberCount: MEMBERS.length,
    planRevision: 2,
    tombstoned: false,
    readOnly: false,
  };
  return {
    subscribe: () => () => {},
    getSnapshot: () => ({ connection: "open", state: { cards: CARDS } }),
    subscribeBoard: () => ({
      answer: Promise.resolve({ ok: true, value: { boardSubscription: { boardId: BOARD_ID, summary, afterSeq: 0 } } }),
      close: () => {},
    }),
    boardAction: async (action: { action: string }) => ({
      ok: true,
      value: {
        boardAction: {
          action: action.action,
          result:
            action.action === "read"
              ? { boardId: BOARD_ID, epoch: EPOCH, events: EVENTS, highWater: 84, retainedFromSeq: 1, nextAfterSeq: 84, more: false }
              : action.action === "members"
                ? { boardId: BOARD_ID, members: MEMBERS, channels: [{ name: "release", archived: false, createdAt: "2026-12-16T08:00:00Z", subscribers: ["m_cli"] }] }
                : {
                    plan: {
                      boardId: BOARD_ID,
                      revision: 2,
                      goal: {
                        title: "GOAT 2 P0 봇 복구 (20261216.1) + OpenCodex 플리트 자가복구",
                        line: "PR #6136~#6151 머지 및 iOS 시뮬레이터 검증 · OpenCodex 2.100.28 릴리즈",
                      },
                      outcomes: [
                        { id: "o1", channel: "release", members: ["m_cli"], text: "[완료·머지] PR #6136 (b343ff5) — Codex 깨진 PATH 심볼릭 링크 자동 우회 + 실제 원인 표시" },
                        { id: "o2", text: "[PR 오픈·iOS 검증] PR #6137 — 모바일 봇 탭 즉시 표시 + 지금 보내기 + 전송 실패 1줄 사유" },
                        { id: "o3", text: "[완료·머지] #6135 — Pool/Auto-Hub 락 경합·동기 정지·provider.switched 무한 루프 차단" },
                        { id: "o4", text: "[완료·머지] #6149 — 보드 알림 1줄 병합 + 일반 턴 비침습 대기 + 긴급/목표만 즉시 전달" },
                      ],
                    },
                  },
        },
      },
    }),
    command: vi.fn(),
    changeOrchestration: vi.fn(),
  } as unknown as BoardHostClient;
}

for (const theme of ["light", "dark"] as const) {
  it(`renders compact overview with folded attention, outcome tags and active-first members (${theme})`, async () => {
    await page.viewport(580, 920);
    applyHostThemeMode(theme);
    const client = makeClient();
    const host = document.createElement("div");
    host.style.height = "920px";
    host.style.display = "flex";
    host.style.flexDirection = "column";
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<BoardOverview client={client} threadId="owner_visual" visible onOpenThread={vi.fn()} />));
      await expect.poll(() => host.querySelector("[data-board-summary-strip]")).not.toBeNull();

      // Attention folds 9 items down to 3 primary rows (one per author) with an expand button.
      expect(host.querySelectorAll("[data-board-attention-item]")).toHaveLength(3);
      expect(host.querySelector("[data-board-attention-expand]")).not.toBeNull();
      // Raw 36-char hex thread id is compacted cleanly; scoped remote card titles resolve.
      expect(host.textContent).toContain("ALL-CLI PATH/Shim Hardening");
      expect(host.textContent).toContain("thr_04b1\u20264a64");
      expect(host.textContent).not.toContain("thr_04b140785ffd0b0d1d4732d02f274a64");
      // Working member is sorted first in the Members card.
      const firstMember = host.querySelector("[data-board-members] [data-board-member]");
      expect(firstMember?.getAttribute("data-board-member")).toBe("m_cli");
      expect(firstMember?.getAttribute("data-working")).toBe("true");

      await document.fonts.ready;
      await page.screenshot({ path: `../../../../.vitest/board/overview-${theme}.png` });

      await act(async () => host.querySelector<HTMLButtonElement>('[data-board-channel="main"]')!.click());
      expect(host.querySelector('[data-board-seq="64"]')).toBeNull();
      await act(async () => host.querySelector<HTMLButtonElement>('[data-board-outcome="o1"] [data-board-seq-link="64"]')!.click());
      await expect.poll(() => host.querySelector('[data-board-seq="64"]')?.getAttribute("data-highlighted")).toBe("true");
      expect(host.querySelector('[data-board-channel="all"]')?.getAttribute("aria-selected")).toBe("true");

      // Expanding shows all 9 attention items cleanly without horizontal overflow.
      await act(async () => host.querySelector<HTMLButtonElement>("[data-board-attention-expand]")!.click());
      expect(host.querySelectorAll("[data-board-attention-item]")).toHaveLength(9);
      const pane = host.querySelector<HTMLElement>("[data-board-overview]")!;
      expect(pane.scrollWidth).toBeLessThanOrEqual(pane.clientWidth);
    } finally {
      await act(async () => root.unmount());
      host.remove();
      __resetThemeStoreForTests();
    }
  });
}
