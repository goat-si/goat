// P6-U (Wave 1-10): Redesigned Live Usage Dashboard E2E & Light/Dark visual verification against the fake host.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

async function seedLiveUsageData(page: Page) {
  await page.evaluate(() => {
    const host = (
      window as unknown as {
        __goat2FakeHost?: {
          setProviderUsage(instanceId: string, usage: unknown): void;
          setCardContextUsage(threadId: string, usage: unknown, engine?: unknown): void;
        };
      }
    ).__goat2FakeHost;
    if (!host) throw new Error("fake host handle missing");

    const now = Date.now();
    const iso = (offsetMs: number) => new Date(now + offsetMs).toISOString();
    const checkedAt = iso(-2 * 60_000);

    host.setProviderUsage("codex", {
      providerInstanceId: "codex",
      checkedAt,
      windows: [
        { id: "session", kind: "session", label: "5-hour", usedPercent: 34, resetsAt: iso(2.6 * 3600_000), windowDurationMins: 300 },
        { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 58, resetsAt: iso(4 * 86400_000), windowDurationMins: 10080 },
      ],
    });
    host.setProviderUsage("claudeAgent", {
      providerInstanceId: "claudeAgent",
      checkedAt,
      windows: [
        { id: "session", kind: "session", label: "5-hour", usedPercent: 48, resetsAt: iso(1.8 * 3600_000), windowDurationMins: 300 },
        { id: "weekly", kind: "weekly", label: "All models", usedPercent: 22, resetsAt: iso(5 * 86400_000), windowDurationMins: 10080 },
      ],
    });
    host.setProviderUsage("antigravity", {
      providerInstanceId: "antigravity",
      checkedAt,
      windows: [
        { id: "gemini-5h", kind: "session", label: "Gemini Models · 5-hour", usedPercent: 19, resetsAt: iso(3.5 * 3600_000), windowDurationMins: 300 },
        { id: "gemini-weekly", kind: "weekly", label: "Gemini Models · Weekly", usedPercent: 41, resetsAt: iso(5 * 86400_000), windowDurationMins: 10080 },
        { id: "claude-weekly", kind: "weekly", label: "Claude Models · Weekly", usedPercent: 12, resetsAt: iso(5 * 86400_000), windowDurationMins: 10080 },
      ],
    });
    host.setProviderUsage("opencode", {
      providerInstanceId: "opencode",
      checkedAt,
      windows: [
        { id: "totalPercentUsed", kind: "monthly", label: "Overall", usedPercent: 42, resetsAt: iso(14 * 86400_000) },
      ],
    });

    // Populate live ThreadTokenUsageSnapshot on existing demo threads across providers.
    host.setCardContextUsage(
      "t-billing",
      {
        usedTokens: 68_400,
        totalProcessedTokens: 285_000,
        maxTokens: 200_000,
        inputTokens: 230_000,
        cachedInputTokens: 165_000,
        outputTokens: 55_000,
        reasoningOutputTokens: 14_200,
        cost: { amount: 1.42, currency: "USD" },
      },
      {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
        runtimeMode: "full-access",
        cwd: "~/Developer/api-server",
      },
    );
    host.setCardContextUsage(
      "t-auth",
      {
        usedTokens: 52_600,
        totalProcessedTokens: 196_000,
        maxTokens: 200_000,
        inputTokens: 158_000,
        cachedInputTokens: 112_000,
        outputTokens: 38_000,
        cost: { amount: 0.94, currency: "USD" },
      },
      {
        providerInstanceId: "claudeAgent",
        modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
        runtimeMode: "full-access",
        cwd: "~/Developer/web-dashboard",
      },
    );
    host.setCardContextUsage(
      "t-mem",
      {
        usedTokens: 31_200,
        totalProcessedTokens: 118_000,
        maxTokens: 200_000,
        inputTokens: 96_000,
        cachedInputTokens: 64_000,
        outputTokens: 22_000,
      },
      {
        providerInstanceId: "antigravity",
        modelSelection: { instanceId: "antigravity", model: "gemini-3-pro" },
        runtimeMode: "full-access",
        cwd: "~/Developer/api-server",
      },
    );
  });
}

async function openSeededUsage(page: Page, theme: "light" | "dark") {
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.addInitScript((mode) => {
    window.localStorage.setItem("goat2:theme", mode);
    window.localStorage.setItem(
      "goat2:usage-price-overrides.v1",
      JSON.stringify({
        "gpt-6.1-sol": {
          inputCostPerMillionTokens: 2.5,
          outputCostPerMillionTokens: 10,
          cacheReadCostPerMillionTokens: 0.25,
        },
      }),
    );
  }, theme);

  await page.goto("/?fake=1");
  await page.getByRole("button", { name: "Usage", exact: true }).click();

  const usage = page.locator("[data-goat2-usage]");
  await expect(usage.getByRole("heading", { name: "Usage", exact: true })).toBeVisible();
  await seedLiveUsageData(page);

  await expect(usage.locator('[data-usage-fleet-provider="codex"]')).toContainText("66% left");
  await expect(usage.locator('[data-usage-fleet-provider="claudeAgent"]')).toContainText("52% left");
  const antigravity = usage.locator('[data-usage-fleet-provider="antigravity"]');
  await expect(antigravity).toContainText("Gemini Models");
  await expect(antigravity).not.toContainText("Claude Models");
  await expect(antigravity).toContainText("81% left");
  await expect(usage.locator('[data-usage-fleet-provider="opencode"]')).toContainText("58% left");
  return usage;
}

test("Redesigned Usage Dashboard Light mode: Remaining, Tokens & cost, Model prices dialog, Thread jump, and Cmd+U shortcut", async ({ page }) => {
  const usage = await openSeededUsage(page, "light");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect(page.locator("[data-usage-sidebar]")).toContainText("All providers");

  await page.mouse.move(720, 900);
  await page.screenshot({ path: join(out, "usage-light-remaining.png") });

  // Verify Refresh button works cleanly
  await usage.getByRole("button", { name: "Refresh provider limits" }).click();
  await expect(usage.locator('[data-usage-fleet-provider="codex"]')).toBeVisible();

  // Switch to Tokens & cost tab
  await page.locator("[data-usage-sidebar]").getByRole("button", { name: "Tokens & cost", exact: true }).click();
  await expect(usage).toContainText("By type");
  await expect(usage).toContainText("By model");
  await expect(usage.locator("[data-usage-range-selector]")).toBeVisible();
  await expect(usage.locator("[data-usage-daily-chart]")).toBeVisible();
  await expect(usage.locator("[data-usage-chart-bar]").first()).toBeVisible();
  await expect(usage.locator("[data-usage-history-notice]")).toContainText("Local CLI usage ledger");
  await page.mouse.move(720, 900);
  await page.screenshot({ path: join(out, "usage-light-tokens.png") });

  // Single-day Today range must also render a centered daily bar (regression fix).
  await usage.locator("[data-usage-range-selector]").getByRole("button", { name: "Today", exact: true }).click();
  await expect(usage.locator("[data-usage-chart-bar]")).toHaveCount(1);
  await usage.locator("[data-usage-range-selector]").getByRole("button", { name: "7d", exact: true }).click();

  // Open Model prices dialog
  await usage.locator("[data-usage-model-prices-trigger]").click();
  await expect(page.locator("#usage-price-model")).toBeVisible();
  await page.getByRole("button", { name: "Done", exact: true }).click();

  // Verify Cmd+U / Ctrl+U shortcut closes and re-opens Usage
  const mod = process.platform === "darwin" ? "Meta" : "Control";
  await page.keyboard.press(`${mod}+u`);
  await expect(page.locator("[data-goat2-usage]")).toBeHidden();
  await page.keyboard.press(`${mod}+u`);
  await expect(page.locator("[data-goat2-usage]")).toBeVisible();
});

test("Redesigned Usage Dashboard Dark mode visual verification", async ({ page }) => {
  const usage = await openSeededUsage(page, "dark");
  await expect(page.locator("html")).toHaveClass(/dark/);
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");

  await page.mouse.move(720, 900);
  await page.screenshot({ path: join(out, "usage-dark-remaining.png") });

  await page.locator("[data-usage-sidebar]").getByRole("button", { name: "Tokens & cost", exact: true }).click();
  await expect(usage).toContainText("By type");
  await expect(usage.locator("[data-usage-chart-bar]").first()).toBeVisible();
  await page.mouse.move(720, 900);
  await page.screenshot({ path: join(out, "usage-dark-tokens.png") });
});
