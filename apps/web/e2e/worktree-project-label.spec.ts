import { expect, test } from "@playwright/test";

const uuid = "38ad751d-d84f-a82d-eac1-d8c789da2d91";

for (const theme of ["light", "dark"] as const) {
  test(`worktree project names in the thread header and linked host tooltip (${theme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto("/?fake=1NEM-1");
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    await page.evaluate((id) => {
      const fake = (window as unknown as { __goat2Fake: {
        cardSubs: Set<string>;
        world: { threads: Record<string, { card: { engine: { modelSelection: object }; cardSeq: number } }> };
        emit(frame: unknown): void;
      } }).__goat2Fake;
      const thread = fake.world.threads["t-copy"]!;
      const root = "/work/goat2";
      const worktreePath = "/home/dev/.goat2/worktrees/goat2/" + id;
      const workspace = { mode: "worktree", root, worktreePath, branch: "dev", managed: true, preparation: null };
      const card = { ...thread.card, workspace, projectId: null, title: "Review worktree changes",
        engine: { ...thread.card.engine, cwd: worktreePath }, cardSeq: thread.card.cardSeq + 100 };
      thread.card = card;
      // A relayed project id is scoped to its host. Its local project feed is unavailable here.
      const peer = { ...card, id: "peer-worktree", title: "GOAT2GOAT", projectId: id,
        machine: { nodeId: "hub", name: "mbp-hub" },
        engine: { ...card.engine, cwd: root, modelSelection: { ...card.engine.modelSelection, model: "gemini-4-neon" } } };
      for (const subId of fake.cardSubs) {
        for (const item of [card, peer, { ...card, id: "archived", title: "Previous worktree", archivedAt: "2026-12-15T00:00:00Z" }]) fake.emit({ type: "card_changed", subId, card: item });
      }
    }, uuid);
    await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
    const crumb = page.locator("[data-thread-header-project]");
    await expect(crumb).toBeVisible();
    const row = page.getByTestId("sidebar-row-card").filter({ hasText: "GOAT2GOAT" });
    await row.hover();
    const tooltip = page.locator("[data-slot=tooltip-popup]").filter({ hasText: "mbp-hub" });
    await expect(tooltip).toBeVisible();
    await expect(tooltip).toContainText("dev");
    await expect(tooltip).toContainText("gemini-4-neon");
    await expect(tooltip).toHaveCSS("opacity", "1");
    await page.screenshot({ animations: "disabled", path: test.info().outputPath(`hover-${theme}.png`) });
    const hoverText = await tooltip.innerText();
    const icon = row.locator("[data-testid^=thread-worktree-]");
    const iconLabel = await icon.getAttribute("aria-label");
    await icon.hover();
    const tip = page.locator("[data-slot=tooltip-popup]").filter({ hasText: "Worktree:" });
    await expect(tip).toHaveCSS("opacity", "1");
    await page.screenshot({ animations: "disabled", path: test.info().outputPath(`icon-${theme}.png`) });
    await page.mouse.move(600, 300);
    await page.keyboard.press("ControlOrMeta+KeyK");
    const palette = page.getByTestId("command-palette");
    await palette.getByRole("combobox").fill("GOAT2GOAT");
    const result = palette.getByRole("option").filter({ hasText: "GOAT2GOAT" }).first();
    await expect(result).toBeVisible();
    const resultText = await result.innerText();
    await page.screenshot({ animations: "disabled", path: test.info().outputPath(`palette-${theme}.png`) });
    await page.keyboard.press("Escape");
    await expect(row).toContainText("goat2");
    const header = await crumb.textContent();
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Memory & Storage" }).click();
    await page.getByRole("tab", { name: "Archived threads" }).click();
    const archived = page.locator('section:has([data-archived-thread="archived"])');
    await expect(archived).toBeVisible();
    await page.screenshot({ animations: "disabled", path: test.info().outputPath(`archive-${theme}.png`) });
    expect.soft(hoverText).toContain("goat2");
    expect.soft(hoverText).not.toContain(uuid);
    expect.soft(iconLabel).toBe("Worktree: goat2 (dev)");
    expect.soft(resultText).toContain("goat2");
    expect.soft(header).toBe("goat2");
    await expect(archived).toHaveAttribute("aria-label", "goat2");
  });
}

for (const theme of ["light", "dark"] as const) {
  test(`worktree project in Inbox and Fleet sessions (${theme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=1NEM-1");
    await page.getByRole("button", { name: /^Inbox,/ }).click();
    await page.evaluate((id) => {
      const fake = (window as unknown as { __goat2Fake: {
        cardSubs: Set<string>;
        world: { threads: Record<string, { card: { engine: object; cardSeq: number } }> };
        emit(frame: unknown): void;
      } }).__goat2Fake;
      const thread = fake.world.threads["t-auth"]!;
      const cwd = "/home/dev/.goat2/worktrees/goat2/" + id;
      const card = { ...thread.card, projectId: null, engine: { ...thread.card.engine, cwd },
        effectiveCwd: cwd, cardSeq: thread.card.cardSeq + 100 };
      thread.card = card;
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
    }, uuid);
    await page.locator("[data-inbox-item]").filter({ hasText: "Fix flaky auth" }).click();
    const detail = page.locator("[data-inbox-detail] header");
    await expect(detail).toContainText("Fix flaky auth");
    await page.screenshot({ animations: "disabled", path: test.info().outputPath(`inbox-${theme}.png`) });
    const header = await detail.innerText();
    await page.goto("/?fake=machine-picker");
    await page.waitForFunction(() => "__goat2Fake" in window);
    await page.evaluate((id) => {
      const fake = (window as unknown as { __goat2Fake: {
        cardSubs: Set<string>;
        world: { threads: Record<string, { card: { engine: object; cardSeq: number } }> };
        emit(frame: unknown): void;
      } }).__goat2Fake;
      const base = fake.world.threads["t-billing"]!.card;
      const cwd = "C:/Users/dev/.goat2/worktrees/goat2/" + id;
      const card = { ...base, id: "worktree-session", title: "GOAT2GOAT", projectId: null,
        machine: { nodeId: "studio-node", name: "Mac Studio" },
        engine: { ...base.engine, cwd }, effectiveCwd: cwd, cardSeq: base.cardSeq + 100 };
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
    }, uuid);
    await page.getByRole("button", { name: "More & customize rail" }).click();
    await page.locator("[data-rail-hidden-jump=fleet]").click();
    await page.locator('[data-fleet-machine-node="studio-node"]').click();
    const session = page.locator("[data-fleet-session-row]").filter({ hasText: "GOAT2GOAT" });
    await expect(session).toBeVisible();
    await page.screenshot({ animations: "disabled", path: test.info().outputPath(`fleet-${theme}.png`) });
    expect.soft(header).toContain("goat2");
    expect.soft(header).not.toContain(uuid);
    await expect(session).toContainText("goat2");
    await expect(session).not.toContainText(uuid);
  });
}
