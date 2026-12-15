import "../app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { boardStoreOfThread } from "../features/board/index.ts";
import { applyHostThemeMode, __resetThemeStoreForTests } from "../hooks/useTheme";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, FAKE_BOARD_OWNER_THREAD_ID as threadId } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { BoardOverview } from "./BoardOverview.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

for (const theme of ["light", "dark"] as const) {
  it(`requires review of the current plan before replacing it (${theme})`, async () => {
    await page.viewport(theme === "light" ? 420 : 960, 860);
    applyHostThemeMode(theme);
    const client = new HostClient(new FakeHost(demoWorld(), { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const store = boardStoreOfThread(client, threadId)!;
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const click = async (selector: string) => act(async () => host.querySelector<HTMLButtonElement>(selector)!.click());
    const concurrentSave = async (expectedRevision: number, title: string) => {
      await act(async () => {
        const result = await client.boardAction({ action: "plan_update", input: {
          boardId: store.boardId, expectedRevision, goal: { title, line: "Check both themes" },
          outcomes: [{ id: "other", text: "Test narrow layouts" }],
        } });
        expect(result.ok).toBe(true);
      });
    };
    try {
      await act(async () => root.render(<BoardOverview client={client} threadId={threadId} onClose={vi.fn()} onOpenThread={vi.fn()} />));
      await expect.poll(() => host.querySelector("[data-board-edit-plan]")).not.toBeNull();
      await click("[data-board-edit-plan]");
      await act(async () => store.updatePlanDraft((draft) => ({ ...draft, goal: { ...draft.goal, title: "Publish the board" } })));
      await concurrentSave(1, "Review the board");
      await click("[data-board-plan-save]");
      await expect.poll(() => store.getSnapshot().plan.conflict).toBe(true);
      const save = host.querySelector<HTMLButtonElement>("[data-board-plan-save]")!;
      const editor = host.querySelector<HTMLFormElement>("[data-board-plan-editor]")!;
      await document.fonts.ready;
      await page.screenshot({ path: `../../../../.vitest/board/conflict-${theme}.png` });
      expect(save.disabled).toBe(true);
      expect(editor.textContent).toContain("Review the board");
      expect(editor.textContent).toContain("Test narrow layouts");
      expect(editor.querySelector("input[type=text],input:not([type])")?.getAttribute("value")).toBe("Publish the board");
      expect(editor.scrollWidth).toBeLessThanOrEqual(editor.clientWidth);
      await act(async () => editor.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
      expect(store.getSnapshot().plan.saving).toBe(false);
      await click("input[type=checkbox]");
      expect(save.disabled).toBe(false);
      await concurrentSave(2, "Review the mobile board");
      await expect.poll(() => save.disabled).toBe(true);
      await click("input[type=checkbox]");
      await click("[data-board-plan-save]");
      await expect.poll(() => store.getSnapshot().plan.draft).toBeNull();
      expect(store.getSnapshot().view.plan).toMatchObject({ revision: 4, goal: { title: "Publish the board" } });
    } finally {
      await act(async () => root.unmount());
      client.close();
      host.remove();
      __resetThemeStoreForTests();
    }
  });
}
