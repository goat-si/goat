// UX audit fixes (docs/design/ux-bug-audit-plan.md), what a person gets:
// - the terminal's split / new / close / move buttons are at least 24x24 (WCAG 2.2 2.5.8), floating group and the
//   terminal sidebar header alike;
// - the worktree restore banner keeps its explanation readable in a narrow column: the actions wrap below it instead of
//   squeezing it to a few characters per line, and at 1440 it stays one row;
// - Settings > Providers' refresh button is named by what it shows (WCAG 2.5.3 Label in Name): the "Checked …" status
//   is text beside it, not inside a button named "Check all providers again".
import { expect, test, type Locator, type Page } from "@playwright/test";

const drawer = '[data-thread-terminal-drawer][data-terminal-owner="drawer"]';

async function boxes(buttons: Locator) {
  const out: Array<{ name: string; w: number; h: number }> = [];
  for (const button of await buttons.all()) {
    const box = (await button.boundingBox())!;
    out.push({ name: (await button.getAttribute("aria-label")) ?? "", w: Math.round(box.width), h: Math.round(box.height) });
  }
  return out;
}

async function openDrawer(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.keyboard.press("ControlOrMeta+j");
  const terminal = page.locator(drawer);
  await expect(terminal.getByRole("button", { name: /^Split Terminal Horizontally/ })).toBeVisible();
  return terminal;
}

test("terminal action buttons are at least 24x24, alone and with the terminal sidebar", async ({ page }) => {
  const terminal = await openDrawer(page);
  const actions = terminal.getByRole("button", { name: /^(Split Terminal|New Terminal|Close Demo Terminal|Move)/ });
  const single = await boxes(actions);
  expect(single.length).toBeGreaterThanOrEqual(4);
  for (const b of single) expect(Math.min(b.w, b.h), b.name).toBeGreaterThanOrEqual(24);
  // A second terminal brings the terminal sidebar and its header buttons.
  await terminal.getByRole("button", { name: /^Split Terminal Horizontally/ }).first().click();
  await expect(terminal.locator(".xterm-helper-textarea, textarea")).toHaveCount(2);
  // The header actions; each terminal row's own close button is a list-row control, not part of this group.
  const withSidebar = await boxes(terminal.getByRole("button", { name: /^(Split Terminal|New Terminal|Move)/ }).filter({ visible: true }));
  expect(withSidebar.length).toBeGreaterThanOrEqual(3);
  for (const b of withSidebar) expect(Math.min(b.w, b.h), b.name).toBeGreaterThanOrEqual(24);
});

for (const width of [390, 768, 1440]) {
  test(`worktree restore banner keeps its explanation readable at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/?fake=worktree-restore");
    // The banner's explanation block (title + body), found by what it says.
    const title = page.getByText("This thread's worktree was cleaned up to save space.", { exact: true });
    await expect(title).toBeVisible();
    const textBlock = title.locator("xpath=..");
    const banner = textBlock.locator("xpath=..");
    const [text, row, restore] = await Promise.all([textBlock.boundingBox(), banner.boundingBox(), banner.getByRole("button", { name: "Restore", exact: true }).boundingBox()]);
    if (width === 1440) {
      // Wide: one row, explanation and actions side by side.
      expect(Math.abs(restore!.y + restore!.height / 2 - (text!.y + text!.height / 2)), "one row at 1440").toBeLessThan(text!.height);
      return;
    }
    // Narrow: the explanation is never squeezed below 16rem (256px) beside the actions; when the banner has no room
    // for both, the explanation takes the whole content box and the actions wrap below it.
    const padding = await banner.evaluate((el) => parseFloat(getComputedStyle(el).paddingLeft) + parseFloat(getComputedStyle(el).paddingRight));
    const content = row!.width - padding;
    expect(text!.width, "explanation width").toBeGreaterThanOrEqual(Math.min(256, content) - 1);
    if (restore!.y < text!.y + text!.height - 1) expect(text!.width + restore!.width, "side by side only with room").toBeLessThanOrEqual(content);
    else expect(text!.width, "wrapped: full width").toBeGreaterThanOrEqual(content - 1);
  });
}

test("Providers refresh: the button's name contains what it shows, and the status sits beside it", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1PBB-2");
  const refresh = page.getByRole("button", { name: "Check all providers again" });
  await expect(refresh).toBeVisible();
  const shown = (await refresh.innerText()).trim();
  expect(shown === "" || "Check all providers again".toLowerCase().includes(shown.toLowerCase()), `visible text "${shown}"`).toBe(true);
  const box = (await refresh.boundingBox())!;
  expect(Math.min(box.width, box.height)).toBeGreaterThanOrEqual(24);
  await refresh.click();
  await expect(page.locator("[data-providers-check-status]")).toHaveText(/\S/);
});
