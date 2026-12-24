// @vitest-environment jsdom
// The unread dot over the whole App: opening the main bot's chat clears it, a later briefing brings it back, and the
// host's briefing stays unread so the card stays.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runProactiveAction } from "./proactiveClient.ts";
import { click, flush, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

// The whole App mounts per test; on a loaded machine that alone can take seconds.
vi.setConfig({ testTimeout: 30_000 });
beforeEach(setUpDom);
afterEach(tearDown);

type Mounted = Awaited<ReturnType<typeof mountBotHome>>;

const dot = (m: Mounted) => m.container.querySelector("[data-bot-sidebar] [data-proactive-attention-dot]");
const card = (m: Mounted) => m.container.querySelector("[data-proactive-briefing-card]");

async function openBot(m: Mounted, botId: string) {
  await click(m.container.querySelector(`[data-tile="${botId}"], [data-bot-row="${botId}"]`), botId);
}

/** A second briefing, with its own id and draft, as the host would send one. Returns once the screen has been told:
 *  subscribers hear about frames on the next animation frame, so a fixed short wait can leave before React has it. */
async function newBriefing(m: Mounted) {
  const latestId = () => m.client.getSnapshot().state.proactiveStatus?.latestBriefing?.id;
  const before = latestId();
  let told = false;
  const stop = m.client.subscribe(() => {
    if (latestId() !== before) told = true;
  });
  await act(async () => {
    await runProactiveAction(m.client, { action: "run_now", forceIncludeRecent: true });
  });
  await waitFor(() => told, "the new briefing to reach the screen");
  stop();
}

async function mountAway(): Promise<Mounted> {
  const m = await mountBotHome({ pinned: ["main"] });
  await act(async () => { m.host.enableProactiveScene(); });
  await waitFor(() => dot(m), "the unread dot");
  return m;
}

describe("proactive unread dot", () => {
  it("clears when the main bot chat opens, stays clear for the seen draft, and returns for a new briefing", async () => {
    const m = await mountAway();
    await openBot(m, "main");
    await waitFor(() => !dot(m), "the dot to clear");
    // Nothing was marked read on the host, so the card is there.
    await waitFor(() => card(m), "the briefing card");
    expect(m.host.received.some((f) => f.type === "proactive_action" && f.action.action === "mark_briefing_read")).toBe(false);

    // Away again: the same briefing and the same waiting draft stay quiet.
    await openBot(m, "reviewer");
    await flush(10);
    expect(dot(m)).toBeNull();

    await newBriefing(m);
    await waitFor(() => dot(m), "the dot for the new briefing");

    await openBot(m, "main");
    await waitFor(() => !dot(m), "the dot to clear again");
  });

  it("does not show for a briefing that arrives while the chat is on screen", async () => {
    const m = await mountAway();
    await openBot(m, "main");
    await waitFor(() => !dot(m), "the dot to clear");
    await newBriefing(m);
    expect(dot(m)).toBeNull();
    await openBot(m, "reviewer");
    await flush(10);
    expect(dot(m)).toBeNull();
  });

  it("shows an unread briefing again after a reload until the chat is opened", async () => {
    const first = await mountAway();
    await openBot(first, "main");
    await waitFor(() => !dot(first), "the dot to clear");
    tearDown();
    setUpDom();

    const second = await mountAway();
    await flush(10);
    expect(dot(second)).not.toBeNull();
    await openBot(second, "main");
    await waitFor(() => !dot(second), "the dot to clear after the reload");
  });
});
