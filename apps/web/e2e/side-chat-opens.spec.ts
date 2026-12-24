// Owner report 2026-12-24: in a side chat, clicking an artifact card or a document link did nothing. Each opens a tab
// beside the side chat's in the main thread's right panel and shows its content; a side chat opened as a full thread
// opens them in its own panel. Scene "side-chat-opens" (src/host/demoSideChatOpens.ts).
import { expect, test, type Page } from "@playwright/test";

const SIDE = "[data-side-chat-surface]";
const tabs = (page: Page) => page.getByRole("tablist", { name: "Panel tabs" }).getByRole("tab");
const selected = (page: Page) => page.getByRole("tablist", { name: "Panel tabs" }).locator('[role="tab"][aria-selected="true"]');

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.mouse.move(700, 120);
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

async function openSideChat(page: Page, scheme: "light" | "dark") {
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => localStorage.setItem("goat:preview-panel-width", "760")); // Room for every tab's name.
  await page.goto("/?fake=side-chat-opens");
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Slash");
  await expect(page.locator(SIDE)).toBeVisible();
}

for (const scheme of ["light", "dark"] as const) {
  test("a side chat's artifact, documents and attachment open as tabs beside it (" + scheme + ")", async ({ page }) => {
    await openSideChat(page, scheme);
    await expect(tabs(page)).toHaveCount(1);
    await expect(page.locator(SIDE + ' [data-markdown-file-link$="native-sessions.md"]')).toHaveText(/native-sessions\.md · L97–100/);
    await shot(page, "side-chat-" + scheme);

    await page.locator(SIDE + " button[data-artifact-chip]").click();
    await expect(tabs(page)).toHaveCount(2);
    await expect(selected(page)).toHaveAttribute("aria-label", /Sidebar flicker report/);
    await expect(page.locator("[data-right-panel-column] [data-artifact-viewer]")).toBeVisible();
    await expect(page.frameLocator("[data-right-panel-column] iframe").getByRole("heading").first()).toBeVisible();
    await shot(page, "side-chat-artifact-" + scheme);

    // Back to the side chat, its conversation is still there; documents outside the workspace open at their lines.
    await tabs(page).first().click();
    await page.locator(SIDE + ' [data-markdown-file-link$="codex-resume-argv.ts"]').click();
    await expect(tabs(page)).toHaveCount(3);
    const files = page.locator("[data-files-surface]");
    await expect(files.getByText("resumeArgv")).toBeInViewport();
    await shot(page, "side-chat-document-" + scheme);
    await tabs(page).first().click();
    await page.locator(SIDE + ' [data-markdown-file-link$="native-sessions.md"]').click();
    await expect(tabs(page)).toHaveCount(4);
    await expect(files.getByText("The session id is read from the rollout file.")).toBeInViewport();
    await shot(page, "side-chat-document-range-" + scheme);

    // The same link again goes back to its tab.
    await tabs(page).first().click();
    await page.locator(SIDE + ' [data-markdown-file-link$="native-sessions.md"]').click();
    await expect(tabs(page)).toHaveCount(4);
    await expect(selected(page)).toHaveAttribute("aria-label", /native-sessions\.md/);

    await tabs(page).first().click();
    await page.locator(SIDE).getByRole("button", { name: /^Preview resume-notes\.md/ }).click();
    await expect(tabs(page)).toHaveCount(5);
    await expect(page.locator('[data-attachment-surface="demo-side-note"]')).toBeVisible();
  });
}

test("a side chat opened as a full thread opens its links in its own panel", async ({ page }) => {
  await openSideChat(page, "light");
  await page.locator("[data-side-chat-overflow-trigger]").click();
  await page.locator("[data-side-chat-menu-open-full]").click();
  const main = page.locator('[data-timeline="t-side-opens"]');
  await expect(main).toBeVisible();
  await main.locator('[data-markdown-file-link$="native-sessions.md"]').click();
  await expect(page.locator("[data-files-surface]")).toContainText("The session id is read from the rollout file.");
  await main.locator("button[data-artifact-chip]").click();
  await expect(page.locator("[data-right-panel-column] [data-artifact-viewer]")).toBeVisible();
  await expect(tabs(page)).toHaveCount(2);
});
