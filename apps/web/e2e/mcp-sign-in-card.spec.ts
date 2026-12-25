// The sign-in card of an external MCP server in the thread's composer dock, in Light and Dark: a sign-in that ended, one
// that needs more permissions, and the step after the button.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

const THREAD = "t-copy";

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: dir + "/" + name + ".png" });
}

async function openCard(page: Page, scheme: "light" | "dark", target: Record<string, unknown>, title: string) {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.goto("/?fake=1NEM-1");
  // The first page of a run waits for the dev server to compile the app.
  await page.getByTestId("sidebar-settled-shelf-toggle").click({ timeout: 40_000 });
  await page.locator('[data-sidebar-row="goat2-local:' + THREAD + '"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="' + THREAD + '"]')).toBeVisible();
  await page.evaluate(
    ({ thread, target, title }) => {
      type Thread = { card: Record<string, unknown>; lines: Record<string, unknown>[] };
      const fake = (window as unknown as { __goat2Fake: { world: { threads: Record<string, Thread> }; append(t: Thread, event: Record<string, unknown>): void } }).__goat2Fake;
      const t = fake.world.threads[thread]!;
      fake.append(t, {
        type: "request.opened",
        requestId: "mcpauth_1",
        runId: null,
        itemId: null,
        kind: "handoff",
        summary: title,
        origin: "engine",
        handoff: { target, title, location: "GOAT Settings > Skills & MCP" },
      });
    },
    { thread: THREAD, target, title },
  );
  const card = page.locator("[data-mcp-sign-in-card]");
  await expect(card).toBeVisible();
  return card;
}

for (const scheme of ["light", "dark"] as const) {
  test(`names the server and the account, and dismisses (${scheme})`, async ({ page }) => {
    const card = await openCard(page, scheme, { kind: "mcp_sign_in", server: "linear", accountId: "work" }, "Sign in to linear again");
    await expect(card).toContainText("Sign in to linear again");
    await expect(card).toContainText("Account: work");
    await expect(page.locator("[data-handoff-take-over]")).toHaveCount(0);
    await saveShot(page, `mcp-sign-in-${scheme}`);
    await card.getByRole("button", { name: "Dismiss" }).click();
    await expect(card).toHaveCount(0);
  });

  test(`asks for more access (${scheme})`, async ({ page }) => {
    const card = await openCard(page, scheme, { kind: "mcp_sign_in", server: "linear", moreAccess: true }, "Allow more access for linear");
    await expect(card).toContainText("Allow more access for linear");
    await saveShot(page, `mcp-sign-in-more-access-${scheme}`);
  });
}
