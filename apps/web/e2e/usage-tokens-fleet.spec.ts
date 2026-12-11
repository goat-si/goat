// Usage > Tokens & cost across machines: another machine's own CLI token and cost ledger (read over Pen 2 by the
// connected host), Today by hour as bars or lines, and the 30-day and all-time contribution calendars of the merged
// fleet ledger, in light and dark. The fake host serves query_usage machine / fleet as goat2-host does.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { provider_capabilities__example as CAPABILITIES } from "../../../packages/contracts-rs/test/fixtures.gen.ts";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

const DAY = 86_400_000;

/** A deterministic ledger: `days` of history ending today, two providers, a busy afternoon. */
function buildLedger(seed: number, days: number, scale: number, nowMs: number) {
  let state = seed;
  const random = () => {
    state = (state * 1_103_515_245 + 12_345) % 2_147_483_648;
    return state / 2_147_483_648;
  };
  const agg = (tokens: number, cost: number) => ({
    eventCount: Math.max(1, Math.round(tokens / 40_000)),
    inputTokens: Math.round(tokens * 0.35),
    cacheReadTokens: Math.round(tokens * 0.5),
    cacheWriteTokens: 0,
    outputTokens: Math.round(tokens * 0.12),
    reasoningTokens: tokens - Math.round(tokens * 0.35) - Math.round(tokens * 0.5) - Math.round(tokens * 0.12),
    totalTokens: tokens,
    cacheHitRate: 0.58,
    estimatedCostUsd: cost,
    effectiveCostUsd: cost,
    pricedEventCount: Math.max(1, Math.round(tokens / 40_000)),
    unpricedEventCount: 0,
  });
  const sum = (rows: Array<{ aggregate: ReturnType<typeof agg> }>) =>
    agg(rows.reduce((s, r) => s + r.aggregate.totalTokens, 0), rows.reduce((s, r) => s + r.aggregate.effectiveCostUsd, 0));
  const dayKey = (offset: number) => new Date(nowMs - offset * DAY).toISOString().slice(0, 10);
  const byDay: Array<{ day: string; provider: string; sessionCount: number; aggregate: ReturnType<typeof agg> }> = [];
  for (let offset = days - 1; offset >= 0; offset -= 1) {
    const weekday = new Date(nowMs - offset * DAY).getUTCDay();
    const busy = weekday === 0 || weekday === 6 ? 0.25 : 1;
    if (random() < (weekday === 0 ? 0.55 : 0.12)) continue;
    for (const [provider, share] of [["codex", 0.7], ["claude", 0.3]] as const) {
      const tokens = Math.round(scale * share * busy * (0.2 + random() * random() * 3));
      if (tokens < 1_000) continue;
      byDay.push({ day: dayKey(offset), provider, sessionCount: 1 + Math.floor(random() * 6 * busy), aggregate: agg(tokens, tokens / 260_000) });
    }
  }
  const today = dayKey(0);
  const byHour = [] as Array<{ hour: string; provider: string; sessionCount: number; aggregate: ReturnType<typeof agg> }>;
  for (let hour = 0; hour <= new Date(nowMs).getUTCHours(); hour += 1) {
    const curve = hour < 7 ? 0.05 : hour < 12 ? 0.6 : hour < 19 ? 1 : 0.35;
    for (const [provider, share] of [["codex", 0.65], ["claude", 0.35]] as const) {
      const tokens = Math.round((scale / 12) * share * curve * (0.4 + random()));
      if (tokens < 500) continue;
      byHour.push({ hour: today + "T" + String(hour).padStart(2, "0"), provider, sessionCount: 1 + Math.floor(random() * 3), aggregate: agg(tokens, tokens / 260_000) });
    }
  }
  const sessionsOf = (name: string, rows: ReadonlyArray<{ provider: string; aggregate: ReturnType<typeof agg> }>, at: string) =>
    rows.slice(-12).reverse().map((row, index) => ({
      provider: row.provider,
      sessionId: "sess-" + name + "-" + index,
      models: [row.provider === "codex" ? "gpt-6.1-sol" : "claude-opus-5-5"],
      lastSeen: at,
      aggregate: row.aggregate,
    }));
  const window = (name: string, from: number) => {
    const rows = byDay.filter((row) => row.day >= dayKey(from));
    const providers = ["codex", "claude"].map((provider) => ({ provider, aggregate: sum(rows.filter((r) => r.provider === provider)) }));
    return {
      window: name,
      totals: sum(rows),
      byProvider: providers,
      byModel: [
        { provider: "codex", model: "gpt-6.1-sol", aggregate: providers[0]?.aggregate },
        { provider: "claude", model: "claude-opus-5-5", aggregate: providers[1]?.aggregate },
      ],
      byDay: rows,
      bySession: sessionsOf(name, rows, new Date(nowMs).toISOString()),
    };
  };
  const todayBucket = {
    ...window("today", 0),
    byHour,
    totals: sum(byHour),
    byProvider: ["codex", "claude"].map((provider) => ({ provider, aggregate: sum(byHour.filter((r) => r.provider === provider)) })),
    bySession: sessionsOf("today", byHour, new Date(nowMs).toISOString()),
  };
  return {
    generatedAt: new Date(nowMs).toISOString(),
    today: todayBucket,
    week7d: window("week7d", 6),
    month30d: window("month30d", 29),
    quarter90d: window("quarter90d", 89),
    all: window("all", days),
  };
}

function codexEntry(at: string) {
  return {
    instanceId: "codex",
    driver: "codex",
    enabled: true,
    showInteractionModeToggle: true,
    planMode: { supported: true },
    capabilities: CAPABILITIES,
    probe: { installed: true, version: "0.172.0", cli: "present", status: "ready", auth: { status: "authenticated", type: "chatgpt", label: "ChatGPT Pro", canLogout: true }, models: [], checkedAt: at },
    usage: { providerInstanceId: "codex", checkedAt: at, windows: [{ id: "primary", kind: "session", label: "Session", usedPercent: 31, resetsAt: at, windowDurationMins: 300 }] },
  };
}

async function openTokens(page: Page, theme: "light" | "dark") {
  await page.setViewportSize({ width: 1440, height: 1100 });
  await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), theme);
  await page.goto("/?fake=1");
  await page.waitForFunction(() => "__goat2FakeHost" in window);
  const nowMs = Date.parse("2026-12-11T15:20:00.000Z");
  const local = buildLedger(7, 420, 9_000_000, nowMs);
  const studio = buildLedger(31, 260, 14_000_000, nowMs);
  const at = new Date().toISOString();
  await page.evaluate(({ local, studio, entry }) => {
    const host = (window as unknown as {
      __goat2FakeHost: {
        setUsageLedger(snapshot: unknown): void;
        serveRemoteUsageLedgers(byNode: unknown, local: unknown): void;
        serveFleetProviders(byNode: unknown, local: unknown): void;
        serveFleetUsage(machines: unknown): void;
        showFleetSnapshot(snapshot: unknown): void;
      };
    }).__goat2FakeHost;
    host.setUsageLedger(local);
    host.serveRemoteUsageLedgers({ "mac-studio": studio, macbookpro2: "unreachable" }, { nodeId: "lidge", name: "lidge" });
    host.serveFleetProviders({}, [entry]);
    const remote = ["mac-studio", "macbookpro2"];
    host.serveFleetUsage(remote.map((nodeId) => ({ machine: { nodeId, name: nodeId }, state: "online", lastSeenAt: entry.usage.checkedAt, providers: [{ instanceId: "codex", driver: "codex", usage: { ...entry.usage, route: "native" } }] })));
    const machine = (nodeId: string, isRemote: boolean) => ({ status: { machine: { nodeId, name: nodeId }, state: "online", version: "0.0.0+demo", ...(isRemote ? { path: "direct" } : {}) } });
    host.showFleetSnapshot({ machines: [machine("lidge", false), ...remote.map((nodeId) => machine(nodeId, true))] });
  }, { local, studio, entry: codexEntry(at) });
  await page.getByRole("button", { name: "Usage", exact: true }).click();
  const usage = page.locator("[data-goat2-usage]");
  await page.locator('[data-usage-nav-view="tokens"]').click();
  await expect(page.locator('[data-usage-nav-machine="mac-studio"]')).toBeVisible();
  return usage;
}

async function pickRange(page: Page, label: string) {
  await page.locator('[data-usage-range-selector] [data-slot="toggle"]', { hasText: label }).first().click();
}

async function pickView(page: Page, label: string) {
  await page.locator('[data-usage-chart-view-selector] [data-slot="toggle"]', { hasText: label }).first().click();
}

for (const theme of ["light", "dark"] as const) {
  test("Usage tokens: another machine's ledger by hour as bars and lines (" + theme + ")", async ({ page }) => {
    const usage = await openTokens(page, theme);
    await page.locator('[data-usage-nav-machine="mac-studio"]').click();
    await expect(usage.locator('[data-usage-machine-scope="mac-studio"]')).toBeVisible();
    await pickRange(page, "Today");
    const chart = usage.locator("[data-usage-daily-chart]");
    await expect(chart).toContainText("Tokens by hour");
    await expect(chart.locator("[data-usage-chart-column]")).toHaveCount(24);
    await pickView(page, "Bar");
    await expect(usage.locator('[data-usage-chart-kind="bar"]')).toBeVisible();
    await page.mouse.move(720, 1080);
    await page.screenshot({ path: join(out, "usage-remote-hourly-bar-" + theme + ".png") });
    await pickView(page, "Line");
    await expect(usage.locator('[data-usage-chart-kind="line"]')).toBeVisible();
    await chart.locator('[data-usage-chart-column="14"]').hover();
    await expect(usage.locator("[data-usage-chart-tooltip]")).toBeVisible();
    await page.screenshot({ path: join(out, "usage-remote-hourly-line-" + theme + ".png") });
    await pickRange(page, "7d");
    await expect(usage.locator('[data-usage-chart-kind="line"]')).toBeVisible();
    await chart.locator("[data-usage-chart-column]").nth(5).hover();
    await expect(usage.locator("[data-usage-chart-tooltip]")).toBeVisible();
    await page.screenshot({ path: join(out, "usage-remote-7d-line-" + theme + ".png") });
    // Lines stack vertically like the bars: Claude is drawn on top of Codex, so its line is never below Codex's.
    await pickRange(page, "Today");
    const knotYs = async (provider: string) =>
      ((await chart.locator('[data-usage-chart-line="' + provider + '"]').getAttribute("d")) ?? "")
        .split(" C")
        .map((part) => Number(part.trim().split(" ").pop()?.split(",")[1]));
    const codexYs = await knotYs("codex");
    const claudeYs = await knotYs("claude");
    expect(claudeYs).toHaveLength(codexYs.length);
    expect(claudeYs.every((y, i) => y <= (codexYs[i] ?? 0))).toBe(true);
    expect(claudeYs.some((y, i) => y < (codexYs[i] ?? 0))).toBe(true);

    // A machine that does not answer says so instead of showing another machine's numbers.
    await page.locator('[data-usage-nav-machine="macbookpro2"]').click();
    await expect(usage.locator('[data-usage-remote-tokens-notice="macbookpro2"]')).toContainText("did not answer");
  });

  test("Usage tokens: All machines merged with 30-day and all-time heatmaps (" + theme + ")", async ({ page }) => {
    const usage = await openTokens(page, theme);
    await expect(usage.locator("[data-usage-fleet-machines]")).toBeVisible();
    await expect(usage.locator('[data-usage-fleet-machine="macbookpro2"]')).toHaveAttribute("data-status", "unreachable");
    await pickRange(page, "30d");
    const heatmap = usage.locator("[data-usage-heatmap]");
    await expect(heatmap.locator("[data-usage-heatmap-cell]")).toHaveCount(30);
    await usage.locator("[data-usage-daily-chart]").scrollIntoViewIfNeeded();
    await heatmap.locator("[data-usage-heatmap-cell]").nth(25).hover();
    await expect(heatmap.locator("[data-usage-heatmap-tooltip]")).toBeVisible();
    await page.screenshot({ path: join(out, "usage-fleet-heatmap-30d-" + theme + ".png") });
    await pickRange(page, "All");
    await expect(heatmap.locator("[data-usage-heatmap-month]").first()).toBeVisible();
    await heatmap.locator("[data-usage-heatmap-cell]").last().focus();
    await expect(heatmap.locator("[data-usage-heatmap-tooltip]")).toBeVisible();
    await page.screenshot({ path: join(out, "usage-fleet-heatmap-all-" + theme + ".png") });
  });
}
