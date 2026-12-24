// #6109: top sections with status marks, one-line rows, + to start a thread in a section and inline rename, in Light
// and Dark. The scene gives t-copy an unread completion beside running and waiting threads.
import { expect, test, type Page } from "@playwright/test";

const stored = JSON.stringify({ hideInProjects: true, sections: [
  { id: "rel", title: "Release", collapsed: false, members: ["t-billing", "t-csv", "t-copy", "t-auth"] },
  { id: "ops", title: "Ops", collapsed: false, members: ["t-mem", "t-cron"] },
] });

async function open(page: Page, scheme: "light" | "dark") {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=sidebar-sections");
  await page.evaluate(value => localStorage.setItem("goat2:sidebar:top-sections:v1", value), stored);
  await page.reload();
  await page.locator("[data-sidebar-row]").first().waitFor();
  if (!await page.locator('[data-sidebar-view="projects"]').count()) {
    await page.locator("[data-sidebar-organize-trigger]").first().click();
    await page.locator('[data-organize-section="group-by"]').click();
    await page.locator('[data-organize-group="project"]').click();
    await page.keyboard.press("Escape");
    await expect(page.locator('[data-organize-section="group-by"]')).toBeHidden();
  }
  await expect(page.locator('[data-sidebar-view="projects"]')).toBeVisible();
  // Escape hands focus back to the Organize button, whose tooltip would cover the sections in the screenshots.
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.mouse.move(900, 800);
}
const member = (page: Page, id: string) => page.locator('[data-top-member="' + id + '"]');
const sidebar = { x: 0, y: 0, width: 340, height: 560 };

for (const scheme of ["light", "dark"] as const) {
  test(scheme + ": section rows show running, unread, needs-input and approval, then go one line", async ({ page }) => {
    await open(page, scheme);
    await expect(member(page, "t-billing").locator('[data-top-status="working"] [data-sidebar-spinner]')).toBeVisible();
    await expect(member(page, "t-copy").locator('[data-top-status="done"]')).toBeVisible();
    await expect(member(page, "t-csv").locator('[data-top-status="input"]')).toBeVisible();
    await expect(member(page, "t-auth").locator('[data-top-status="approval"]')).toBeVisible();
    await expect(member(page, "t-billing").locator("[data-top-project]")).toHaveText("api-server");
    await page.screenshot({ path: test.info().outputPath("sections-" + scheme + ".png"), clip: sidebar });
    const first = (await member(page, "t-billing").boundingBox())!.height;
    // A compact row carries data-top-compact too, for its style. The button is the one that is no row.
    const compact = page.locator("[data-top-compact]:not([data-top-member])");
    await compact.click();
    await expect(compact).toHaveAttribute("aria-pressed", "true");
    await expect(member(page, "t-billing").locator("[data-top-project]")).toHaveCount(0);
    expect((await member(page, "t-billing").boundingBox())!.height).toBeLessThan(first);
    await member(page, "t-billing").hover();
    await expect(page.locator('[data-slot="tooltip-viewport"]')).toHaveText("api-server");
    await page.screenshot({ path: test.info().outputPath("sections-compact-" + scheme + ".png"), clip: sidebar });
  });

  test(scheme + ": + on a section starts a thread that lands in the section", async ({ page }) => {
    await open(page, scheme);
    const release = page.locator('[data-top-section="rel"]');
    await release.locator("[data-top-new-thread]").click();
    const banner = page.locator("[data-new-thread-section]");
    await expect(banner).toContainText("Starting this session will add it to Release");
    await expect(page.locator("[data-new-thread-toolbar]")).toBeVisible();
    await page.screenshot({ path: test.info().outputPath("section-new-thread-" + scheme + ".png") });
    await banner.locator("[data-new-thread-section-skip]").click();
    await expect(banner).toHaveCount(0);
    await release.locator("[data-top-new-thread]").click();
    await expect(banner).toBeVisible();
    const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
    await input.fill("Draft the release notes");
    await input.press("Enter");
    await expect(release.locator("[data-top-member]")).toHaveCount(5);
    // #6198: the new thread is the most recent activity, so Recent activity (the default sort) lists it first.
    await expect(release.locator("[data-top-member]").first()).toContainText("Draft the release notes");
    await expect(page.locator('[data-top-section="ops"] [data-top-member]')).toHaveCount(2);
  });
}

// #6198: section rows follow the sidebar's thread sort. With Recent activity a thread that just got a message rises to
// the top of its own section; Creation date orders by when each thread started. The sections keep their order and every
// row keeps its provider icon.
test("section rows follow the sidebar thread sort while the sections keep their order", async ({ page }) => {
  await open(page, "light");
  const order = () => page.locator("[data-top-section]").evaluateAll(sections => sections.map(section =>
    section.getAttribute("data-top-section") + ":" + [...section.querySelectorAll("[data-top-member]")].map(row => row.getAttribute("data-top-member")).join(",")));
  await expect.poll(order).toEqual(["rel:t-billing,t-auth,t-csv,t-copy", "ops:t-mem,t-cron"]);
  await page.screenshot({ path: test.info().outputPath("section-sort-before-send.png"), clip: sidebar });

  await member(page, "t-copy").click();
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await input.fill("Shorten the welcome step");
  await input.press("Enter");
  await expect.poll(order).toEqual(["rel:t-copy,t-billing,t-auth,t-csv", "ops:t-mem,t-cron"]);
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.mouse.move(900, 800);
  await page.screenshot({ path: test.info().outputPath("section-sort-recent-activity.png"), clip: sidebar });
  for (const row of await page.locator("[data-top-member]").all()) {
    await expect(row.locator('[role="img"][aria-label]')).toHaveCount(1);
  }

  await page.locator("[data-sidebar-organize-trigger]").first().click();
  await page.locator('[data-organize-section="sort-by"]').click();
  await page.locator('[data-organize-thread-sort="created_at"]').click();
  await page.keyboard.press("Escape");
  await expect.poll(order).toEqual(["rel:t-csv,t-billing,t-auth,t-copy", "ops:t-cron,t-mem"]);
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.mouse.move(900, 800);
  await page.screenshot({ path: test.info().outputPath("section-sort-creation-date.png"), clip: sidebar });
});

test("Rename thread works from a section row while its project row is hidden", async ({ page }) => {
  await open(page, "light");
  await expect(page.locator('[data-sidebar-row="goat2-local:t-auth"]')).toHaveCount(0);
  await member(page, "t-auth").click({ button: "right" });
  const rename = page.locator("[data-context-menu]").getByText("Rename thread", { exact: true });
  await expect(rename).toBeEnabled();
  await rename.click();
  const input = page.locator('[data-top-section="rel"] input[aria-label]');
  await expect(input).toBeFocused();
  await input.fill("Fix auth redirect flake");
  await input.press("Enter");
  await expect(member(page, "t-auth")).toContainText("Fix auth redirect flake");
});
