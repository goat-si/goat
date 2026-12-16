import "../app.css";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { applyHostThemeMode, __resetThemeStoreForTests } from "../hooks/useTheme";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { memoryStorage } from "../host/outbox";
import { demoWorld } from "../host/demoWorld";
import { blankCard, FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI } from "../ui-state/uiState";

for (const theme of ["light", "dark"] as const) {
  it(`places pinned threads with active/unread work in Pinned above Priority and opens Side Chat file links in a new tab (${theme})`, async () => {
    await page.viewport(1280, 760);
    applyHostThemeMode(theme);
    useRightPanelStore.setState({ byThreadKey: {} });

    const world = demoWorld();
    const base = world.threads["t-billing"]!;
    const now = "2026-12-16T08:40:00Z";
    const earlier = "2026-12-16T08:10:00Z";

    // Pinned thread with an unread launched child (mirrors the screenshot bug where it stayed in Priority).
    const pinnedParent = blankCard("t-pin-study", "user", "2장 치트시트로 기말 A+ 공부", now, {
      botId: null,
      model: "gemini-4-neon",
      cwd: "/demo",
      parent: null,
    });
    const pinnedWithFlag = { ...pinnedParent, pinnedAt: earlier, pinOrderKey: "a0" };
    const unreadChild = {
      ...blankCard("t-pin-study-child", "user", "기출 요약", now, { botId: null, model: "gemini-4-neon", cwd: "/demo", parent: null }),
      latestRunCompletedAt: now,
      lastVisitedAt: earlier,
      unread: true,
      launchedBy: {
        kind: "launch" as const,
        threadId: "t-pin-study",
        environmentId: null,
        environmentLabel: null,
        threadTitle: "2장 치트시트로 기말 A+ 공부",
        via: "thread_launch" as const,
      },
    };

    // Main thread with a Side Chat whose assistant reply holds a file:// hyperlink.
    const sideCard = {
      ...blankCard("t-side-files", "user", "Side 1", now, { botId: null, model: "gemini-4-neon", cwd: "/demo", parent: null }),
      sideChatOf: base.card.id,
      latestAnswerExcerpt: "Check notes.md for the full breakdown.",
    };
    const sideLines = [
      makeLine(1, earlier, {
        type: "input.accepted",
        inputId: "in_side_1",
        mode: "steer",
        text: "Where are the notes?",
        attachments: [],
        from: { kind: "user" },
        clientRequestId: "req_side_1",
      }),
      makeLine(2, earlier, {
        type: "run.started",
        runId: "run_side_file",
        inputIds: ["in_side_1"],
        generation: 1,
        engineRef: { driver: "codex", id: "sess-side-file" },
      }),
      makeLine(3, now, {
        type: "item.completed",
        runId: "run_side_file",
        engineLocator: null,
        item: makeItem(sideCard.id, "run_side_file", "item_side_file", now, {
          type: "assistant_message",
          phase: "final_answer",
          messageId: "msg_side_file",
          text: "Check [notes.md](file:///demo/docs/notes.md#L12) for the full breakdown.",
          streaming: false,
        }),
      }),
      makeLine(4, now, { type: "run.finished", runId: "run_side_file", outcome: "completed" }),
    ];

    world.threads[pinnedWithFlag.id] = { card: pinnedWithFlag, lines: [] };
    world.threads[unreadChild.id] = { card: unreadChild, lines: [] };
    world.threads[sideCard.id] = { card: sideCard, lines: sideLines };

    const mainRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(base.card.id));
    useRightPanelStore.getState().openSideChat(mainRef, { threadId: sideCard.id, title: "Side 1" });

    const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "integration" });
    const host = document.createElement("div");
    host.style.cssText = "width:1280px;height:760px";
    document.body.append(host);
    const root = createRoot(host);
    try {
      root.render(
        <HostProvider value={{ client, now: () => new Date(now), desktop: false, build: null }}>
          <ThreadMode
            ui={{ ...DEFAULT_UI, mode: "threads", threadId: base.card.id }}
            setUi={() => {}}
            rail={null}
            lights={null}
            stamp={null}
            toggleSidebar={() => {}}
          />
        </HostProvider>,
      );

      // 1. Pinned thread with unread child renders between Pinned header and Priority header.
      await vi.waitFor(() => {
        expect(host.querySelector('[data-testid="sidebar-pinned-header"]')).not.toBeNull();
        expect(host.querySelector('[data-testid="sidebar-priority-header"]')).not.toBeNull();
      });
      const pinnedHeader = host.querySelector('[data-testid="sidebar-pinned-header"]')!;
      const priorityHeader = host.querySelector('[data-testid="sidebar-priority-header"]')!;
      const pinnedRow = Array.from(host.querySelectorAll<HTMLElement>("[data-sidebar-row]")).find((el) =>
        el.textContent?.includes("2장 치트시트로 기말 A+ 공부"),
      );
      expect(pinnedRow).toBeDefined();
      expect(pinnedHeader.compareDocumentPosition(pinnedRow!) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
      expect(pinnedRow!.compareDocumentPosition(priorityHeader) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);

      // 2. Side Chat file hyperlink opens a new File tab in the parent thread's Right Panel.
      await vi.waitFor(() => {
        expect(host.querySelector('[data-side-chat-surface] button[data-markdown-file-link]')).not.toBeNull();
      });
      host.querySelector<HTMLButtonElement>('[data-side-chat-surface] button[data-markdown-file-link]')!.click();

      await vi.waitFor(() => {
        const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, mainRef);
        expect(panel.activeSurfaceId).toBe("file:docs/notes.md");
        expect(panel.surfaces.map((s) => s.kind)).toEqual(["side-chat", "file"]);
      });

      await document.fonts.ready;
      await page.screenshot({ element: host, path: `../../../../.vitest/pinned-sidechat-${theme}.png` });
    } finally {
      root.unmount();
      client.close();
      host.remove();
      useRightPanelStore.setState({ byThreadKey: {} });
      __resetThemeStoreForTests();
    }
  });
}
