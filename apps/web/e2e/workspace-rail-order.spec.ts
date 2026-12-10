import { expect, test } from "@playwright/test";

test("drag and keyboard reorder across the rail, survive reload, and compose with More", async ({ page }) => {
  // The empty fake scene serves real demo bots and uses the normal persisted UiStore.
  await page.goto("/?fake=");
  const icon = (id: string) => page.locator(`[data-rail-icon="${id}"]`);
  const button = (id: string) => icon(id).locator("[data-rail-hover-target]");
  const visibleOrder = () => page.locator("[data-rail-icon]").evaluateAll((items) => items.map((item) => item.getAttribute("data-rail-icon")));
  const main = "rail:main", threads = "rail:threads", more = "rail:more", reviewer = "rail:bot:reviewer";
  await expect(button(main)).toBeVisible();
  const nav = page.locator("[data-rail-nav-scroll]");
  await expect(nav).toHaveCSS("flex-grow", "0");
  await expect(nav).toHaveCSS("flex-shrink", "1");
  await button(more).click();
  await page.locator('[data-rail-option="reviewer"]').click();
  await page.keyboard.press("Escape");
  await expect(button(reviewer)).toBeVisible();
  const initial = await visibleOrder();
  expect(initial.slice(0, 4)).toEqual([main, reviewer, threads, more]);

  await button(threads).dragTo(page.locator("[data-host-app]"), { targetPosition: { x: 300, y: 100 } });
  expect(await visibleOrder()).toEqual(initial);
  const foreign = await page.evaluateHandle(() => {
    const transfer = new DataTransfer();
    transfer.setData("text/plain", "rail:main");
    return transfer;
  });
  await button(threads).dispatchEvent("drop", { dataTransfer: foreign });
  expect(await visibleOrder()).toEqual(initial);
  await button(threads).dragTo(button(main));
  await expect.poll(visibleOrder).toEqual([threads, main, reviewer, ...initial.slice(3)]);
  await expect(button(threads)).not.toHaveAttribute("aria-current", "page");
  await button(reviewer).dragTo(button("usage"));
  const mixed = await visibleOrder();
  expect(mixed.indexOf(reviewer)).toBe(mixed.indexOf("usage") + 1);
  await page.reload();
  await expect.poll(visibleOrder).toEqual(mixed);
  await button(more).click();
  await page.locator('[data-rail-move-up="usage"]').click();
  await expect.poll(visibleOrder).toEqual(mixed.map((id) => id === "usage" ? "decisions" : id === "decisions" ? "usage" : id));
  await page.keyboard.press("Escape");

  // Cross the Paper divider using the keyboard and keep focus through the DOM reparent.
  const aboveDivider = (await visibleOrder())[3];
  if (!aboveDivider) throw new Error("Expected four icons above the rail divider");
  await button(aboveDivider).focus();
  await page.keyboard.press("Alt+Shift+ArrowDown");
  await expect(button(aboveDivider)).toBeFocused();
  expect((await visibleOrder())[4]).toBe(aboveDivider);
  await button(threads).focus();
  await page.keyboard.press("Enter");
  await expect(button(threads)).toHaveAttribute("aria-current", "page");

  await button(more).click();
  await page.locator("[data-rail-reset]").click();
  await expect.poll(visibleOrder).toEqual(initial);
  await page.keyboard.press("Escape");
  await button(reviewer).dragTo(page.getByRole("button", { name: "Account and settings" }));
  expect((await visibleOrder()).slice(-2)).toEqual([reviewer, "rail:account"]);
  await button(reviewer).click();
  await expect(button(reviewer)).toHaveAttribute("data-active", "true");
  await expect(page.locator("[data-rail-footer] [draggable=true]")).toHaveCount(1);
});

test("Account starts in the footer, moves and opens from its saved position, and returns to its dock", async ({ page }) => {
  // Upgrade a profile that predates direct rail drag and has a saved middle-destination order.
  await page.addInitScript(() => {
    if (!localStorage.getItem("goat2.ui.v1")) localStorage.setItem("goat2.ui.v1", JSON.stringify({
      railPrefs: { order: ["usage", "decisions"], shown: [], hidden: [] },
    }));
  });
  await page.goto("/?fake=");
  const account = page.getByRole("button", { name: "Account and settings" });
  const docked = page.locator('[data-rail-footer] [data-rail-icon="rail:account"]');
  const main = page.locator('[data-rail-icon="rail:main"] [data-rail-hover-target]');
  await expect(docked).toBeVisible();
  await expect(main).toBeVisible();
  await expect(page.locator("[data-rail-dest]").first()).toHaveAttribute("data-rail-dest", "usage");
  const original = await account.boundingBox();
  await account.dragTo(main);
  await expect(docked).toHaveCount(0);
  await expect(page.locator("[data-rail-icon]").first()).toHaveAttribute("data-rail-icon", "rail:account");
  await expect(page.locator('[data-slot="menu-popup"]')).toHaveCount(0);
  await page.reload();
  await expect(page.locator("[data-rail-icon]").first()).toHaveAttribute("data-rail-icon", "rail:account");
  await account.click();
  await expect(page.locator('[data-rail-account-action="settings"]')).toBeVisible();
  await page.keyboard.press("Escape");
  await account.focus();
  await page.keyboard.press("Alt+Shift+ArrowDown");
  await expect(account).toBeFocused();
  await expect(page.locator("[data-rail-icon]").nth(1)).toHaveAttribute("data-rail-icon", "rail:account");
  const moved = await account.boundingBox();
  if (!original || !moved) throw new Error("Account geometry missing");
  await page.mouse.move(moved.x + moved.width / 2, moved.y + moved.height / 2);
  await page.mouse.down();
  await page.mouse.move(moved.x + moved.width / 2, moved.y + moved.height + 10, { steps: 5 });
  const dock = page.locator("[data-rail-account-dock]");
  await expect(dock).toBeVisible();
  await dock.hover();
  await page.mouse.move(original.x + original.width / 2, original.y + original.height / 2);
  await page.mouse.up();
  await expect(docked).toBeVisible();
  await page.reload();
  await expect(docked).toBeVisible();
  await account.focus();
  await page.keyboard.press("Alt+Shift+ArrowUp");
  await expect(docked).toHaveCount(0);
  await page.keyboard.press("Alt+Shift+ArrowDown");
  await page.keyboard.press("Alt+Shift+ArrowDown");
  await expect(docked).toBeVisible();
  await expect(account).toBeFocused();
  await account.click();
  await page.locator('[data-rail-account-action="settings"]').click();
  await expect(account).toHaveAttribute("aria-current", "page");
});
