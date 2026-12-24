// @vitest-environment jsdom
// PRD part7/index done-condition 8 and part7/multi-bot "main and member bots" (UI half): a member bot is found in the
// rail "…" search, both one the host already has and one created while the app is open (a New bot or an accepted bot
// proposal both end in the host's bot_changed). The whole App runs over the demo FakeHost (botHomeAppHarness).
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

vi.setConfig({ testTimeout: 30_000 });
beforeEach(setUpDom);
afterEach(tearDown);

function type(el: HTMLInputElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set?.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const popover = () => document.body.querySelector<HTMLElement>("[data-rail-more-popover]");
const shownBots = () => [...(popover()?.querySelectorAll<HTMLElement>("[data-rail-option]") ?? [])].map((el) => el.dataset.railOption);

async function openRailSearch(container: HTMLElement): Promise<HTMLInputElement> {
  await click(container.querySelector('[role="button"][aria-label="More & customize rail"]'), "the rail … button");
  return waitFor(() => popover()?.querySelector<HTMLInputElement>('input[aria-label="Search bots"]'), "the rail bot search");
}

describe("rail … search finds member bots", () => {
  it("lists every bot, member bots included, and narrows to the member bot whose name is typed", async () => {
    const { container } = await mountBotHome({ pinned: ["main"] });
    const search = await openRailSearch(container);
    expect(shownBots()).toEqual(expect.arrayContaining(["main", "reviewer", "standup", "scout"]));
    const sidebar = [...container.querySelectorAll<HTMLElement>("[data-bot-roster] [data-bot-row]")].map((el) => el.dataset.botRow);
    expect(shownBots(), "the sidebar's order").toEqual(["main", ...sidebar]);

    type(search, "stand");
    expect(shownBots()).toEqual(["standup"]);
    const row = popover()!.querySelector<HTMLElement>('[data-rail-option="standup"]')!;
    expect(row.textContent).toContain("Standup");
    expect(row.getAttribute("aria-label")).toBe("Pin Standup to rail");

    type(search, "nobody by this name");
    expect(shownBots()).toEqual([]);
    expect(popover()!.textContent).toContain("No matching bots.");
  });

  it("finds a member bot the host creates while the app is open", async () => {
    const { container, client } = await mountBotHome({ pinned: ["main"] });
    const search = await openRailSearch(container);
    type(search, "digest");
    expect(shownBots()).toEqual([]);

    await act(async () => {
      const r = await client.command({
        type: "create_bot",
        name: "Daily Digest",
        purpose: "Sums up the day",
        face: { shape: "round", color: "slate", goat: false },
        modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      });
      expect(r.ok).toBe(true);
    });
    const created = await waitFor(() => popover()?.querySelector<HTMLElement>("[data-rail-option^=\"bot-\"]"), "the new member bot in the rail search");
    expect(created.textContent).toContain("Daily Digest");
    expect(created.getAttribute("aria-label")).toBe("Pin Daily Digest to rail");
    expect(shownBots()).toEqual([created.dataset.railOption]);

    type(search, "");
    expect(shownBots()).toEqual(expect.arrayContaining(["main", "standup", created.dataset.railOption]));
  });
});
