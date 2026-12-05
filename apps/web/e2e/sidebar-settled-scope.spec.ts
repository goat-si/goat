import { expect, test } from "@playwright/test";

// P5-U2 S25 v1 parity: the settled shelf's tail starts over at its first page (10) when the project scope changes
// (v1 Sidebar.tsx:388-396,946-947, SETTLED_TAIL_INITIAL_COUNT 10 / SETTLED_TAIL_PAGE_COUNT 25).
test("the settled tail resets when the project scope changes", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await expect(page.getByTestId("sidebar-settled-shelf-toggle")).toBeVisible();
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { projectSubs: Set<string>; cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    const p = (id: string) => ({ id, title: id, workspaceRoot: "/Users/you/" + id, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null });
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: [p("api-server"), p("web-dashboard")] });
    const base = fake.world.threads["t-copy"]!.card;
    for (let i = 0; i < 40; i++) {
      const projectId = i % 2 === 0 ? "web-dashboard" : "api-server";
      const card = { ...base, id: "t-settled-" + i, title: "Settled " + i, projectId, cwd: "/Users/you/" + projectId, cardSeq: 20000 + i, updatedAt: new Date(Date.UTC(2026, 10, 20, 0, 0, i)).toISOString() };
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
    }
  });
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const settled = page.locator('[data-goat2-thread-list] [data-testid="sidebar-row-card"][data-sidebar-parent="shelf:settled"]');
  await expect(settled).toHaveCount(10);
  await page.locator('[data-sidebar-row="settled:more"]').click();
  await expect(settled).toHaveCount(35);
  await page.getByLabel("Filter threads by project", { exact: true }).click();
  await page.getByRole("option", { name: "web-dashboard" }).click();
  await expect(page.getByLabel("Filter threads by project: web-dashboard", { exact: true })).toBeVisible();
  await expect(settled).toHaveCount(10);
});

test("the open project filter follows a change in the most recent thread", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await expect(page.getByTestId("sidebar-settled-shelf-toggle")).toBeVisible();
  let cardSeq = 30000;
  const emitActivity = (active: "oak" | "elm") => page.evaluate(({ latest, seq }) => {
    const fake = (window as unknown as { __goat2Fake: {
      projectSubs: Set<string>;
      cardSubs: Set<string>;
      world: { threads: Record<string, { card: Record<string, unknown> }> };
      emit(frame: unknown): void;
    } }).__goat2Fake;
    const projects = ["oak", "elm"];
    const initial = "2026-11-29T00:00:00Z";
    if (seq === 30000) {
      const records = projects.map(id => ({ id, title: id, workspaceRoot: "/work/" + id,
        defaultModelSelection: null, scripts: [], createdAt: initial, updatedAt: initial, deletedAt: null }));
      for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: records });
    }
    for (const projectId of projects) {
      const at = latest === projectId ? "2026-12-01T00:00:00Z" : initial;
      const card = { ...fake.world.threads["t-copy"]!.card, id: "row-" + projectId, projectId,
        createdAt: at, updatedAt: at, latestUserMessageAt: at, cardSeq: seq };
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
    }
  }, { latest: active, seq: cardSeq++ });
  await emitActivity("oak");
  await page.getByLabel("Filter threads by project", { exact: true }).click();
  const projects = page.getByRole("option", { name: /^(oak|elm)$/ });
  await expect(projects.nth(0)).toHaveAccessibleName("oak");
  await expect(projects.nth(1)).toHaveAccessibleName("elm");
  await emitActivity("elm");
  await expect(projects.nth(0)).toHaveAccessibleName("elm");
  await expect(projects.nth(1)).toHaveAccessibleName("oak");
  await projects.first().click();
  const elm = page.getByLabel("Filter threads by project: elm", { exact: true });
  await expect(elm).toBeVisible();
  await emitActivity("oak");
  await elm.focus();
  await page.keyboard.press("Enter");
  await expect(projects.first()).toHaveAccessibleName("oak");
  await projects.first().click({ modifiers: ["Shift"] });
  await page.keyboard.press("Escape");
  await expect(projects).toHaveCount(0);
  await expect(page.getByLabel("Filter threads by project: oak, elm", { exact: true })).toBeVisible();
  await emitActivity("elm");
  await expect(page.getByLabel("Filter threads by project: elm, oak", { exact: true })).toBeVisible();
});
