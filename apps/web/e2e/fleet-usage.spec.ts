// Lane goat2_p6_fleet_usage: the Usage page shows every machine's provider limits, one row per account, against the
// fake host's fleet usage scene. Screenshots of the merged view go to e2e/out (light and dark).
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

const SHARED = "acct1_209ea5a025a585fb35f58fc2277231cf";
const OTHER = "acct1_00112233445566778899aabbccddeeff";
const CLAUDE = "acct1_8f0c2d1e9a7b6c5d4e3f2a1b0c9d8e7f";

async function seedFleet(page: Page) {
  await page.evaluate(
    ({ shared, other, claude }) => {
      const host = (window as unknown as { __goat2FakeHost?: { setFleetUsage(machines: unknown[]): void } }).__goat2FakeHost;
      if (!host) throw new Error("fake host handle missing");
      const now = Date.now();
      const iso = (offsetMs: number) => new Date(now + offsetMs).toISOString();
      const codex = (accountKey: string | null, label: string | null, checkedMinAgo: number, session: number, weekly: number) => ({
        instanceId: "codex",
        driver: "codex",
        usage: {
          providerInstanceId: "codex",
          checkedAt: iso(-checkedMinAgo * 60_000),
          windows: [
            { id: "session", kind: "session", label: "5-hour", usedPercent: session, resetsAt: iso(2.4 * 3600_000), windowDurationMins: 300 },
            { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: weekly, resetsAt: iso(3.5 * 86400_000), windowDurationMins: 10080 },
          ],
          ...(accountKey ? { accountKey, accountLabel: label } : {}),
        },
      });
      const claudeUsage = (checkedMinAgo: number, used: number) => ({
        instanceId: "claudeAgent",
        driver: "claudeAgent",
        usage: {
          providerInstanceId: "claudeAgent",
          checkedAt: iso(-checkedMinAgo * 60_000),
          windows: [
            { id: "session", kind: "session", label: "5-hour", usedPercent: used, resetsAt: iso(1.5 * 3600_000), windowDurationMins: 300 },
            { id: "weekly", kind: "weekly", label: "All models", usedPercent: 31, resetsAt: iso(4 * 86400_000), windowDurationMins: 10080 },
          ],
          accountKey: claude,
          accountLabel: "b\u2022\u2022\u2022@lidge.ai",
        },
      });
      const antigravity = (checkedMinAgo: number) => ({
        instanceId: "antigravity",
        driver: "antigravity",
        usage: {
          providerInstanceId: "antigravity",
          checkedAt: iso(-checkedMinAgo * 60_000),
          windows: [{ id: "gemini-weekly", kind: "weekly", label: "Gemini Models \u00b7 Weekly", usedPercent: 27, resetsAt: iso(5 * 86400_000) }],
        },
      });
      host.setFleetUsage([
        {
          machine: { nodeId: "local-mac", name: "Mac Studio" },
          state: "online",
          providers: [codex(shared, "b\u2022\u2022\u2022@lidge.ai", 2, 34, 58), claudeUsage(1, 48), antigravity(3)],
        },
        {
          machine: { nodeId: "cc-04", name: "cc-04" },
          state: "online",
          lastSeenAt: iso(-10_000),
          providers: [codex(shared, "b\u2022\u2022\u2022@lidge.ai", 1, 41, 59), claudeUsage(4, 45)],
        },
        {
          machine: { nodeId: "cc-15", name: "cc-15" },
          state: "online",
          lastSeenAt: iso(-12_000),
          providers: [codex(other, "o\u2022\u2022\u2022@lidge.ai", 3, 12, 20), antigravity(2)],
        },
        {
          machine: { nodeId: "macmini", name: "Mac mini" },
          state: "offline",
          lastSeenAt: iso(-48 * 60_000),
          providers: [codex(shared, "b\u2022\u2022\u2022@lidge.ai", 47, 70, 52)],
        },
      ]);
    },
    { shared: SHARED, other: OTHER, claude: CLAUDE },
  );
}

async function openFleetUsage(page: Page, theme: "light" | "dark") {
  await page.setViewportSize({ width: 1440, height: 1100 });
  await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), theme);
  await page.goto("/?fake=1");
  await seedFleet(page);
  await page.getByRole("button", { name: "Usage", exact: true }).click();
  const usage = page.locator("[data-goat2-usage]");
  await expect(usage.locator("[data-usage-fleet]")).toBeVisible();
  return usage;
}

test("Usage shows one row per account across machines, never merges unknown accounts, greys old readings", async ({ page }) => {
  const usage = await openFleetUsage(page, "light");
  const codex = usage.locator('[data-usage-fleet-section="codex"]');
  // One account on three machines is one row; the second account is its own row.
  await expect(codex.locator("[data-usage-fleet-row]")).toHaveCount(2);
  const shared = codex.locator(`[data-usage-fleet-row="${SHARED}"]`);
  await expect(shared.locator("[data-usage-fleet-machine]")).toHaveCount(3);
  await expect(shared).toContainText("Used on 3 machines");
  await expect(shared).toContainText("Mac Studio (this machine)");
  // The freshest reading wins per window: cc-04 read 59% a minute ago.
  await expect(shared.locator('[data-usage-fleet-window="weekly"]')).toContainText("41% left");
  await expect(shared).toContainText("Updated 1 min ago \u00b7 cc-04");
  await expect(shared).toContainText("Mac mini \u00b7 47 min ago \u00b7 offline");
  // Antigravity reports no account: one row per machine, labelled, never merged.
  const unknown = usage.locator('[data-usage-fleet-section="antigravity"] [data-usage-fleet-row]');
  await expect(unknown).toHaveCount(2);
  await expect(unknown.first()).toContainText("Account unknown");
  await page.screenshot({ path: join(out, "fleet-usage-light.png"), fullPage: true });
});

test("Usage fleet view dark mode", async ({ page }) => {
  const usage = await openFleetUsage(page, "dark");
  await expect(page.locator("html")).toHaveClass(/dark/);
  await expect(usage.locator(`[data-usage-fleet-row="${SHARED}"]`)).toBeVisible();
  await page.screenshot({ path: join(out, "fleet-usage-dark.png"), fullPage: true });
});

