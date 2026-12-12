// P15-6 (#5498): the sidebar's collapsible thread group sections and the Live Orchestration Board on the demo host's
// "orchestration" scene (one thread group across three machines, ?fake=orchestration), in light and dark. The PR's
// screenshots are written to the scratch folder, never to the repository.
import { expect, test, type Page } from "@playwright/test";
import { homedir } from "node:os";

const OUT = homedir() + "/.cache/goat2/scratch/p15-6/";
test.use({ viewport: { width: 1440, height: 900 } });

const received = (page: Page) =>
  page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; request?: { op: string; input: Record<string, unknown> } }> } }).__goat2FakeHost.received);

async function projectsView(page: Page) {
  await page.locator("[data-sidebar-organize-trigger]").click();
  await page.locator('[data-organize-section="group-by"]').click();
  await page.locator('[data-organize-group="project"]').click();
  await page.keyboard.press("Escape");
}

for (const theme of ["light", "dark"] as const) {
  test(`thread group sections and the orchestration board in ${theme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
    await page.goto("/?fake=orchestration");
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await projectsView(page);

    // The spawn's group is a section of opencodex holding the lead (its workers fold under it); the person's
    // "Reviews" section holds the billing thread in api-server.
    const rollout = page.locator('[data-thread-section="tg-rollout"]');
    await expect(rollout.locator('[data-thread-section-toggle="tg-rollout"]')).toContainText("Thread groups rollout");
    await expect(rollout).toContainText("Ship thread groups across the fleet");
    const reviews = page.locator('[data-thread-section="tg-reviews"]');
    await expect(reviews).toContainText("Refactor billing webhooks");
    // Folding a section is remembered; its running billing thread stays in sight, as under a folded project.
    await reviews.locator('[data-thread-section-toggle="tg-reviews"]').click();
    await expect(reviews.locator('[data-thread-section-toggle="tg-reviews"]')).toHaveAttribute("aria-expanded", "false");
    await expect(reviews.locator('[data-thread-section-urgent="tg-reviews"]')).toContainText("Refactor billing webhooks");
    expect(await page.evaluate(() => window.localStorage.getItem("goat2:sidebar:collapsed-thread-groups"))).toBe('["tg-reviews"]');
    await page.screenshot({ path: OUT + `sidebar-sections-${theme}.png`, animations: "disabled" });
    // From here on the board opens and stops a member: it subscribes to nothing new (the dev build's StrictMode
    // already mounted, dropped and remounted the sidebar's feed once before this point).
    const before = (await received(page)).length;

    // The board: per machine, live status, tokens and cost, the needs-you reason and the open PR.
    await rollout.locator('[data-thread-section-toggle="tg-rollout"]').hover();
    await rollout.locator('[data-thread-section-board="tg-rollout"]').click();
    const board = page.locator('[data-orchestration-board="tg-rollout"]');
    await expect(board).toBeVisible();
    await expect(board.locator("[data-board-machine]")).toHaveCount(3);
    await expect(board.locator("[data-board-summary]")).toContainText("Running 2 · Needs you 1 · Idle 1");
    await expect(board.locator("[data-board-needs-you]")).toContainText("Show remote members first or this machine first?");
    await expect(board.locator("[data-board-pr]")).toHaveAttribute("href", "https://github.com/goat-si/goat/pull/5571");
    await expect(board.locator('[data-board-stop="t-orch-lead"]')).toHaveAttribute("data-board-stop-kind", "force");
    await page.screenshot({ path: OUT + `board-${theme}.png`, animations: "disabled" });

    // Force stop the lead on this machine: confirmed, fenced to its run, and its card goes idle.
    await board.locator('[data-board-stop="t-orch-lead"]').click();
    await page.getByRole("button", { name: "Confirm" }).click();
    await expect(board.locator('[data-board-member="t-orch-lead"]')).toHaveAttribute("data-board-member-status", "idle");
    const frames = (await received(page)).slice(before);
    expect(frames.filter((f) => f.type === "orchestration_change").map((f) => f.request)).toEqual([
      { op: "force_stop", input: { threadId: "t-orch-lead", reason: "Force stopped from the orchestration board", runId: "run-orch-lead" } },
    ]);
    // The open board reads the sidebar's thread groups subscription: no new one, none dropped.
    expect(frames.filter((f) => f.type === "subscribe_thread_groups")).toEqual([]);
    expect(frames.filter((f) => f.type === "unsubscribe" && String((f as { subId?: string }).subId).startsWith("thread-groups"))).toEqual([]);
  });
}
