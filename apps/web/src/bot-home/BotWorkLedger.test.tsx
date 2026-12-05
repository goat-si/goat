// @vitest-environment jsdom
// PRD part7/index done-condition 3 and part7/multi-bot right panel Work (UI half of goat2_p7_host_events S5): the bot's
// Tasks list in the right panel names what only the host's work ledger knows (no progress, queued work without a thread)
// once the host says it keeps the ledger (host_status.botWorkLedger), and never from a host that does not say so.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flush, HARNESS_NOW, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

vi.setConfig({ testTimeout: 30_000 });
beforeEach(setUpDom);
afterEach(tearDown);

const ago = (min: number) => new Date(HARNESS_NOW.getTime() - min * 60_000).toISOString();
const ROWS = [
  { workKey: "fix empty list fallback", threadId: "t-fix-empty", title: "Fix empty list fallback", state: "no_progress", since: ago(25) },
  { workKey: "release notes", title: "Draft the release notes", state: "queued", since: ago(1) },
] as const;

describe("right panel Work rows from the host's work ledger", () => {
  it("shows No progress and queued work once host_status.botWorkLedger is on", async () => {
    const { container, host } = await mountBotHome({ botId: "reviewer", panelOpen: true });
    const row = await waitFor(() => container.querySelector<HTMLElement>('[data-task="t-fix-empty"]'), "the running Reviewer task");
    expect(row.textContent).not.toContain("No progress");

    host.serveBotWork("reviewer", ROWS, false);
    await flush(20);
    expect(container.querySelector('[data-task="t-fix-empty"]')!.textContent).not.toContain("No progress");
    expect(container.querySelector("[data-task-queued]")).toBeNull();

    host.serveBotWork("reviewer", ROWS);
    const stalled = await waitFor(() => {
      const el = container.querySelector<HTMLElement>('[data-task="t-fix-empty"]');
      return el?.textContent?.includes("No progress") ? el : null;
    }, "the No progress row");
    expect(stalled.textContent).toContain("No progress · 25m");
    expect(container.querySelector('[data-task-queued="release notes"]')?.textContent).toContain("Draft the release notes");
  });
});

