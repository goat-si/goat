// P3-W: the thread header's five fixed buttons (PRD part3/sidebar.md R0 and section 4: notes · side chat · ≡ · terminal ·
// panel). Notes (no notes service in GOAT 2) is a Planned shell
// (structure/60_planned.md): disabled, described by their Planned tooltip.
import { expect, test, type Page } from "@playwright/test";

test("thread details opens the Agents panel", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  try {
    await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    const details = page.getByRole("dialog", { name: "Thread details" });
    await expect(details).toBeVisible();
    await expect(details.getByText(/usage/i)).toHaveCount(0);
    await details.getByRole("button", { name: /Previous agents/ }).click();
    await expect(page.locator("[data-right-panel-tabbar]").getByRole("tab", { name: /^Agents/ })).toBeVisible();
    await expect(page.getByText("No agents in this thread.")).toBeVisible();
  } catch (error) {
    await page.screenshot({ path: testInfo.outputPath("details-agents-failure.png") });
    throw error;
  }
});

test("an open thread's header shows notes, side chat, details, terminal and panel in that order", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  const controls = page.locator("[data-window-controls]");
  const labels = await controls.locator("[aria-label]").evaluateAll((elements) =>
    elements.map((element) => element.getAttribute("aria-label") ?? ""),
  );
  expect(labels).toEqual([
    "Notes for this thread · not built yet",
    "Toggle side chat",
    "Toggle thread details panel",
    "Toggle terminal drawer",
    "Toggle right panel",
  ]);
  await expect(controls.getByRole("button", { name: "Notes for this thread · not built yet" })).toBeDisabled();
  await expect(controls.locator('[data-planned="thread-notes"]')).toHaveCount(1);
  await expect(controls.getByRole("button", { name: "Toggle thread details panel" })).toBeEnabled();
});

// Gap G11: the header's pieces in order, measured after MiddleTruncate has fitted (it fits in a frame).
async function headerBoxes(page: Page) {
  await expect(page.locator("[data-thread-header]").getByRole("navigation", { name: "Thread breadcrumb" })).toBeVisible();
  await page.waitForTimeout(300);
  return page.evaluate(() => {
    const box = (sel: string) => { const b = document.querySelector(sel)!.getBoundingClientRect(); return { left: b.left, right: b.right, width: b.width }; };
    const title = document.querySelector("[data-thread-header-title] [data-slot=workspace-breadcrumb-text]")!;
    return {
      project: box("[data-thread-header-project]"),
      separator: box("[data-thread-header] li[aria-hidden=true]"),
      title: box("[data-thread-header-title]"),
      stamp: box("[data-window-controls] [data-demo-tag]"),
      controls: box("[data-window-controls]"),
      titleCut: title.scrollWidth > title.clientWidth,
      viewport: window.innerWidth,
    };
  });
}

test("gap G11: in a narrow chat column the header truncates instead of running into the stamp, right panel open or closed (v1 ChatHeader.tsx:330-372, :421)", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  const check = (b: Awaited<ReturnType<typeof headerBoxes>>) => {
    expect(b.project.right).toBeLessThanOrEqual(b.separator.left);
    expect(b.separator.right).toBeLessThanOrEqual(b.title.left);
    // The title (v1 min-w-10) ends before the controls; the stamp is drawn after it and inside the window.
    expect(b.title.width).toBeGreaterThanOrEqual(40);
    expect(b.title.right).toBeLessThanOrEqual(b.controls.left);
    expect(b.title.right).toBeLessThanOrEqual(b.stamp.left);
    expect(b.stamp.width).toBeGreaterThan(0);
    expect(b.stamp.right).toBeLessThanOrEqual(b.viewport);
  };
  // Right panel closed in a narrow window: the same order and no overlap.
  await page.setViewportSize({ width: 900, height: 800 });
  check(await headerBoxes(page));
  // Right panel open: the chat column is about 430px, too narrow for the whole title, which ellipsizes.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.locator("[data-window-controls]").getByRole("button", { name: "Toggle right panel" }).click();
  await expect(page.locator("[data-right-panel-tabbar]")).toBeVisible();
  const open = await headerBoxes(page);
  check(open);
  expect(open.titleCut).toBe(true);
});

test("the header names the thread's host project by its title, never its id (gap G21; v1 ChatHeader.tsx:133)", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const id = "fa62fcf4-8c9b-07ac-9cdb-cb9711788d5e";
  await page.evaluate((projectId) => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; projectSubs: Set<string>; world: { projects?: unknown[]; threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    const projects = [{ id: projectId, title: "direction-board", workspaceRoot: "/Users/you/direction", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }];
    fake.world.projects = projects;
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects });
    const t = fake.world.threads["t-copy"]!;
    t.card = { ...t.card, projectId, cardSeq: (t.card.cardSeq as number) + 100 };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card: t.card });
  }, id);
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  const crumb = page.locator("[data-thread-header-project]");
  await expect(crumb).toHaveAttribute("title", "direction-board");
  await expect(page.locator("[data-thread-header]")).not.toContainText(id);
});
