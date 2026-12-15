import { expect, test } from "@playwright/test";

test("fleet update stays in the rail footer beside the thread sidebar", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=1NEM-1");
  const update = page.locator('[data-fleet-update-trigger="sidebar"]');
  await expect(update).toBeVisible();
  if (process.env.GOAT2_UPDATER_BEFORE === "1") {
    await page.screenshot({ path: process.env.GOAT2_UPDATER_SHOT!, animations: "disabled" });
    return;
  }
  const account = page.getByRole("button", { name: "Account and settings" });
  const search = page.locator('[data-thread-sidebar-header]');
  await expect(search).toBeVisible();
  await expect(page.locator('[data-sidebar] [data-fleet-update-trigger="sidebar"]')).toHaveCount(0);
  await expect(update).toHaveText(/^\d+$/);
  await expect(update).toHaveAttribute("aria-label", /^Updates available: \d+$/);
  await expect(page.locator('[data-rail-footer] [data-fleet-update-trigger="sidebar"]')).toHaveCount(1);
  const [u, a, s] = await Promise.all([update.boundingBox(), account.boundingBox(), search.boundingBox()]);
  expect(u && a && s).toBeTruthy();
  expect(u!.y + u!.height).toBeLessThanOrEqual(a!.y);
  expect(s!.y).toBeLessThan(u!.y);
  const threads = await page.locator("[data-rail-threads]").boundingBox();
  expect(u).toMatchObject({ x: threads!.x, width: threads!.width, height: threads!.height });
  const arrow = await update.locator("svg").boundingBox();
  const badge = await update.locator("span").boundingBox();
  expect(arrow!.x + arrow!.width / 2).toBe(u!.x + u!.width / 2);
  expect(badge!.x).toBeGreaterThan(arrow!.x);
  expect(badge!.y).toBeLessThan(arrow!.y);
  if (process.env.GOAT2_UPDATER_SHOT) await page.screenshot({ path: process.env.GOAT2_UPDATER_SHOT, animations: "disabled" });
  await update.click();
  await expect(page.locator('[data-fleet-update-dialog]')).toBeVisible();
});


test("rail controls stay aligned at large font sizes and keep their keyboard actions", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 660 });
  await page.goto("/?fake=1NEM-1");
  const update = page.locator('[data-fleet-update-trigger="sidebar"]');
  await expect(update).toBeVisible();
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: {
      showFleetSnapshot(snapshot: unknown): void;
      serveMachineIdentity(identity: unknown): void;
    } }).__goat2FakeHost;
    host.showFleetSnapshot({ machines: [{
      status: { machine: { nodeId: "local", name: "Studio" }, state: "online" },
      sample: { pressure: { reasons: [] }, disk: { level: "critical", availableBytes: 2 ** 30 } },
    }] });
    host.serveMachineIdentity({
      ownerName: "김", machineName: "Studio", machines: 1, account: "anonymous", tailscale: "running", needsConfirmation: false,
    });
    document.documentElement.style.fontSize = "20px";
  });
  const warning = page.locator('[data-host-pressure="local"]');
  const account = page.getByRole("button", { name: "Account and settings" });
  await expect(account).toHaveText("김");
  await expect(warning).toHaveAccessibleName("Almost out of disk space");
  const threads = await page.locator("[data-rail-threads]").boundingBox();
  for (const control of [warning, update, account]) {
    expect(await control.boundingBox()).toMatchObject({ x: threads!.x, width: threads!.width, height: threads!.height });
    await expect(control).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  }
  await warning.press("Enter");
  await expect(page.locator('[data-slot="popover-popup"]')).toContainText("1.00 GB");
  await page.keyboard.press("Escape");
  await expect(warning).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(update).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(account).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-rail-account-name]")).toHaveText("김");
});

test("a settled probe leaves the search and thread row in place", async ({ page }) => {
  test.skip(process.env.GOAT2_UPDATER_BEFORE === "1");
  await page.route("**/src/host/fake-host/dispatch.ts*", async (route) => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = 'const value = this.fleetUpdates.check(rawFrame, this.opts.now());';
    const start = source.indexOf(marker);
    if (start < 0) throw new Error("Fake fleet check handler not found");
    const tail = source.slice(start);
    const delayed = tail.replace(/this\.emit\(\{([\s\S]*?)\}\);/, 'setTimeout(() => this.emit({$1}), 2000);');
    if (tail === delayed) throw new Error("Fake fleet check response not found");
    await route.fulfill({ response, body: source.slice(0, start) + delayed });
  });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=1NEM-1");
  const update = page.locator('[data-fleet-update-trigger="sidebar"]');
  const search = page.locator('[data-thread-sidebar-header]');
  const row = page.locator('[data-testid="sidebar-row-card"]').first();
  const account = page.getByRole("button", { name: "Account and settings" });
  await expect(search).toBeVisible();
  await expect(row).toBeVisible();
  await expect(update).toHaveCount(0);
  const [searchBefore, rowBefore, accountBefore] = await Promise.all([search.boundingBox(), row.boundingBox(), account.boundingBox()]);
  expect(searchBefore!.y).toBeLessThan(rowBefore!.y);
  await expect(update).toBeVisible();
  const [searchAfter, rowAfter, accountAfter] = await Promise.all([search.boundingBox(), row.boundingBox(), account.boundingBox()]);
  expect(searchAfter?.y).toBe(searchBefore?.y);
  expect(rowAfter?.y).toBe(rowBefore?.y);
  expect(accountAfter?.y).toBe(accountBefore?.y);
});
