// @vitest-environment jsdom
// PRD part7/index done-condition 5 and part7/work "watchdog" (UI half of goat2_p7_host_events S2): when a bot's worker has
// made no progress for 20 minutes the host tells the bot's conversation once (a quiet line), and the composer dock offers
// Open task (Work Peek) and Keep waiting while that same quiet stretch lasts. Only from a host that says it runs the watchdog
// (host_status.botStallAlerts). The whole App runs over the demo FakeHost.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { click, flush, HARNESS_NOW, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

vi.setConfig({ testTimeout: 30_000 });
beforeEach(setUpDom);
afterEach(tearDown);

const ago = (min: number) => new Date(HARNESS_NOW.getTime() - min * 60_000).toISOString();
const QUIET_SINCE = ago(25);
const NOTICE = '"Fix empty list fallback" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting.';
const stalledRow = [{ workKey: "fix empty list fallback", threadId: "t-fix-empty", title: "Fix empty list fallback", state: "no_progress", since: QUIET_SINCE }] as const;

const dock = () => document.querySelector<HTMLElement>("[data-bot-stall-dock]");
const button = (scope: HTMLElement | null, label: string) => [...(scope?.querySelectorAll("button") ?? [])].find((b) => b.textContent === label) ?? null;

describe("stalled work: one quiet line and Stop / Keep waiting", () => {
  it("offers Stop and Keep waiting for the stalled worker; Keep waiting tells the host and the dock goes", async () => {
    const { host } = await mountBotHome({ botId: "reviewer", panelOpen: true });
    host.serveBotWork("reviewer", stalledRow);
    host.notifyStall("reviewer", "t-fix-empty", QUIET_SINCE);
    const d = await waitFor(dock, "the stall dock");
    // The conversation already has the host's notice; the dock names the work and its quiet stretch without repeating it.
    expect(d.textContent).not.toContain(NOTICE);
    expect(d.textContent).toContain('"Fix empty list fallback": no progress since');
    expect(button(d, "Stop")).not.toBeNull();
    await click(button(d, "Keep waiting"), "Keep waiting");
    await waitFor(() => host.stallWaits.length > 0, "the work_stall_wait command");
    expect(host.stallWaits).toEqual([{ threadId: "t-fix-empty", runId: expect.any(String), lastActivityAt: QUIET_SINCE }]);
    await waitFor(() => dock() === null, "the dock to go");
  });

  it("Stop stops exactly that stalled run through the fenced work_stall_stop (host S2b) and the dock goes", async () => {
    const { container, host } = await mountBotHome({ botId: "reviewer", panelOpen: true });
    host.serveBotWork("reviewer", stalledRow);
    const runId = host.notifyStall("reviewer", "t-fix-empty", QUIET_SINCE);
    const d = await waitFor(dock, "the stall dock");
    expect(button(d, "Open task")).toBeNull();
    await click(button(d, "Stop"), "Stop");
    await waitFor(() => host.stallStops.length > 0, "the work_stall_stop command");
    expect(host.stallStops).toEqual([{ threadId: "t-fix-empty", runId, lastActivityAt: QUIET_SINCE }]);
    await waitFor(() => dock() === null, "the dock to go");
    await waitFor(() => container.querySelector('[data-task="t-fix-empty"][data-task-status="done"]'), "the stopped task");
    expect(host.stallWaits).toEqual([]);
  });

  it("withdraws Stop once the worker starts a new run, so a stale Stop is never sent (review P2)", async () => {
    const { host } = await mountBotHome({ botId: "reviewer", panelOpen: true });
    host.serveBotWork("reviewer", stalledRow);
    host.notifyStall("reviewer", "t-fix-empty", QUIET_SINCE);
    await waitFor(dock, "the stall dock");
    host.startNewRun("t-fix-empty");
    await waitFor(() => dock() === null, "the dock to go when the worker moves on");
    expect(host.stallStops).toEqual([]);
  });

  it("without host_status.botStallStop: Open task opens the stalled worker in the panel and stops nothing (review P1)", async () => {
    const { container, host, store } = await mountBotHome({ botId: "reviewer", panelOpen: true });
    host.botStallStopServed = false;
    host.serveBotWork("reviewer", stalledRow);
    host.notifyStall("reviewer", "t-fix-empty", QUIET_SINCE);
    const d = await waitFor(dock, "the stall dock");
    expect(button(d, "Stop")).toBeNull();
    await click(button(d, "Open task"), "Open task");
    expect(store.get().panelThreadId).toBe("t-fix-empty");
    await flush(50);
    expect(container.querySelector('[data-task="t-fix-empty"][data-task-status="done"]')).toBeNull();
    expect(host.stallWaits).toEqual([]);
  });

  it("shows no Open task / Keep waiting from a host that does not advertise stall alerts", async () => {
    const { host } = await mountBotHome({ botId: "reviewer", panelOpen: true });
    host.serveBotWork("reviewer", stalledRow, false);
    host.notifyStall("reviewer", "t-fix-empty", QUIET_SINCE);
    await flush(200);
    expect(dock()).toBeNull();
  });
});

