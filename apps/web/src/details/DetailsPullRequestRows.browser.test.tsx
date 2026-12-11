// Lane goat2_pr_presentation_parity S6 (owner 2026-12-05: "goat1 방식이 나아"): the ≡ details card shows a thread's linked pull
// requests as GOAT 1's rows (v1 chat/ThreadDetailsThreadPrRows.tsx:31,69 -> ThreadDetailsPrRows.tsx ->
// ThreadDetailsPrRow.tsx:440-505 @916b5ccc1b2): state glyph + two-line title, "#N" with the checks glyph, "Show N more".
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { memoryStorage } from "../host/outbox";
import { demoWorld } from "../host/demoWorld";
import { FakeHost } from "../host/fakeHost";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI } from "../ui-state/uiState";
import { installForgePort } from "../forge/forgePort";
import { createTestForgePort, PR_OPEN } from "../forge/forgeUi.fixtures";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { useRightPanelStore } from "../rightPanelStore";
import "../app.css";

const MERGED: PullRequestSummary = { ...PR_OPEN, number: 7713, url: "https://github.com/goat-si/goat/pull/7713", title: "docs: the second linked pull request", state: "merged", headBranch: "other", checksState: "passing" };
const CLOSED: PullRequestSummary = { ...PR_OPEN, number: 7714, url: "https://github.com/goat-si/goat/pull/7714", title: "chore: a closed one", state: "closed", headBranch: "third" };

it("shows the linked pull requests as GOAT 1's rows: glyph, two-line title, #N with checks, Show N more", async () => {
  await page.viewport(1440, 900);
  const base = createTestForgePort({ enabled: true });
  let subscriptions = 0;
  installForgePort({ ...base, subscribePullRequest: () => { subscriptions++; return () => { subscriptions--; }; }, getThreadPullRequest: async () => ({ pullRequest: PR_OPEN, pullRequests: [PR_OPEN, MERGED, CLOSED] }) });
  const world = demoWorld();
  world.threads["t-billing"]!.card = { ...world.threads["t-billing"]!.card, pullRequests: [PR_OPEN, MERGED, CLOSED] as unknown as NonNullable<typeof world.threads[string]["card"]["pullRequests"]> };
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "integration" });
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  useRightPanelStore.getState().setThreadPanelOpen(rightPanelThreadRef("t-billing"), "inline", false);
  try {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={undefined} toggleSidebar={() => {}} /></HostProvider>);
    await vi.waitFor(() => expect(host.querySelector("[data-header-slot]")?.textContent).toContain("Refactor billing webhooks"));
    const toggle = host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
    if (toggle.getAttribute("aria-expanded") !== "true") await userEvent.click(toggle);
    const section = await vi.waitFor(() => { const s = document.querySelector<HTMLElement>('[aria-label="Version Control"]'); expect(s?.querySelector("[data-thread-pr-rows]")).not.toBeNull(); return s!; });
    // The current pull request: its title in full as the row, not a "#N · +k" chip.
    const row = section.querySelector<HTMLElement>('[data-thread-pr-row="7712"]')!;
    expect(row.textContent).toContain("S12 forge UI slice");
    expect(row.getAttribute("aria-label")).toBe("#7712 Open: S12 forge UI slice");
    expect(row.querySelector("svg.text-pr-open")).not.toBeNull();
    expect(section.textContent).not.toContain("· +2");
    // Under it: "#7712" and the checks glyph (failing).
    const meta = section.querySelector<HTMLElement>("[data-thread-pr-meta]")!;
    expect(meta.textContent).toContain("#7712");
    expect(meta.querySelector('[data-thread-pr-checks="failing"]')).not.toBeNull();
    // The others behind "Show 2 more", each a "#N: title" row with its state glyph.
    const more = section.querySelector<HTMLButtonElement>("[data-thread-pr-show-more]")!;
    expect(more.textContent).toBe("Show 2 more");
    expect(more.getAttribute("aria-expanded")).toBe("false");
    expect(section.querySelector('[data-thread-pr-row="7713"]')).toBeNull();
    await userEvent.click(more);
    await vi.waitFor(() => expect(section.querySelector('[data-thread-pr-row="7713"]')).not.toBeNull());
    expect(section.querySelector('[data-thread-pr-row="7713"]')!.textContent).toBe("#7713: docs: the second linked pull request");
    expect(section.querySelector('[data-thread-pr-row="7713"] svg.text-pr-merged')).not.toBeNull();
    expect(section.querySelector('[data-thread-pr-row="7714"] svg.text-pr-closed')).not.toBeNull();
    expect(more.textContent).toBe("Show less");
    expect(more.getAttribute("aria-expanded")).toBe("true");
    // The chevron on the "#7712" line opens the checks and link menu on #7712, even after another was inspected there.
    const chevron = meta.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]")!;
    expect(subscriptions).toBe(0);
    await userEvent.click(chevron);
    await vi.waitFor(() => expect(subscriptions).toBe(1));
    await vi.waitFor(() => expect(document.querySelector('[data-thread-pr-switcher-item="7713"]')).not.toBeNull());
    await userEvent.hover(document.querySelector<HTMLButtonElement>('[data-thread-pr-switcher-item="7713"]')!);
    await vi.waitFor(() => expect(document.querySelector("[data-thread-pr-popover]")?.textContent).toContain("#7713 docs: the second linked pull request"));
    await userEvent.keyboard("{Escape}");
    await vi.waitFor(() => expect(subscriptions).toBe(0));
    await userEvent.click(chevron);
    await vi.waitFor(() => expect(document.querySelector("[data-thread-pr-popover]")?.textContent).toContain("#7712 S12 forge UI slice"));
    await userEvent.keyboard("{Escape}");
    await page.screenshot({ element: document.querySelector<HTMLElement>('[data-thread-details-panel]') ?? section, path: "../../../.vitest/pr-presentation-details-rows.png" });
    // A row opens that pull request's panel tab.
    await userEvent.click(section.querySelector<HTMLButtonElement>('[data-thread-pr-row="7713"]')!);
    await vi.waitFor(() => expect(JSON.stringify(useRightPanelStore.getState())).toContain("7713"));
  } finally { root.unmount(); client.close(); host.remove(); installForgePort(null); }
});
