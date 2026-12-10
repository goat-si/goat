// Usage page, fleet accounts (lane goat2_usage_account_merge): Codex through OpenCodex reports limits no account key or
// email names, so each machine was its own "Unattributed" card. Readings whose windows reset at the same second fold
// into one "Likely the same account" card; a direct ChatGPT login stays keyed; providers no machine has set up share
// one "Not set up" sidebar row; a stale card says how old its reading is.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { provider_capabilities__example as CAPABILITIES } from "../../../packages/contracts-rs/test/fixtures.gen.ts";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

/** A rolling-window reset as Codex reports it: a whole second, 17 s past the minute (a window started by the account's
 * own first request; calendar resets on a whole minute are never taken as evidence of one account). */
const resetAt = (now: number, offsetMs: number) => new Date(Math.floor(now / 60_000) * 60_000 + 17_000 + offsetMs).toISOString();

function codexEntry(input: {
  readonly checkedAt: string;
  readonly sessionUsed: number;
  readonly weeklyUsed: number;
  readonly sessionReset: string;
  readonly weeklyReset: string;
  readonly direct?: { readonly email: string; readonly accountKey: string; readonly accountLabel: string };
}) {
  const auth = input.direct
    ? { status: "authenticated", type: "chatgpt", label: "ChatGPT Pro", email: input.direct.email, canLogout: true }
    : { status: "unknown", canLogout: false, endpoint: "http://127.0.0.1:10100" };
  return {
    instanceId: "codex",
    driver: "codex",
    enabled: true,
    showInteractionModeToggle: true,
    planMode: { supported: true },
    capabilities: CAPABILITIES,
    probe: { installed: true, version: "0.172.0", cli: "present", status: "ready", auth, models: [], checkedAt: input.checkedAt },
    usage: {
      providerInstanceId: "codex",
      checkedAt: input.checkedAt,
      ...(input.direct ? { accountKey: input.direct.accountKey, accountLabel: input.direct.accountLabel } : {}),
      windows: [
        { id: "primary", kind: "session", label: "Session", usedPercent: input.sessionUsed, resetsAt: input.sessionReset, windowDurationMins: 300 },
        { id: "secondary", kind: "weekly", label: "Weekly", usedPercent: input.weeklyUsed, resetsAt: input.weeklyReset, windowDurationMins: 10080 },
      ],
    },
  };
}

/** A provider listed on the machine but never installed there. */
function missingEntry(instanceId: string, at: string) {
  return {
    instanceId,
    driver: instanceId,
    enabled: true,
    showInteractionModeToggle: false,
    planMode: { supported: false, reason: "the selected provider does not support Plan mode" },
    capabilities: CAPABILITIES,
    probe: { installed: false, version: null, status: "error", auth: { status: "unknown" }, models: [], checkedAt: at, message: "Provider executable is not installed." },
  };
}

async function openFleetUsage(page: Page, theme: "light" | "dark") {
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), theme);
  await page.goto("/?fake=1");
  await page.waitForFunction(() => "__goat2FakeHost" in window);

  const now = Date.now();
  const iso = (offsetMs: number) => new Date(now + offsetMs).toISOString();
  // One OpenCodex upstream account (A) behind cc-01, cc-07 and cc-08, read at different times; another (B) behind cc-03.
  const aSession = resetAt(now, 2.6 * HOUR);
  const aWeekly = resetAt(now, 5 * 24 * HOUR + 11 * HOUR);
  const bSession = resetAt(now, 1.2 * HOUR);
  const bWeekly = resetAt(now, 3 * 24 * HOUR);
  const missing = (at: string) => ["claudeAgent", "opencode", "pi"].map((id) => missingEntry(id, at));
  const at = iso(-MINUTE);
  const machines = {
    "cc-07": [codexEntry({ checkedAt: iso(-40 * MINUTE), sessionUsed: 30, weeklyUsed: 31, sessionReset: aSession, weeklyReset: aWeekly }), ...missing(at)],
    "cc-08": [codexEntry({ checkedAt: iso(-2 * HOUR), sessionUsed: 12, weeklyUsed: 29, sessionReset: aSession, weeklyReset: aWeekly }), ...missing(at)],
    "cc-03": [codexEntry({ checkedAt: iso(-49 * MINUTE), sessionUsed: 8, weeklyUsed: 17, sessionReset: bSession, weeklyReset: bWeekly }), ...missing(at)],
    "mac-studio": [
      codexEntry({
        checkedAt: iso(-2 * MINUTE), sessionUsed: 20, weeklyUsed: 44, sessionReset: aSession, weeklyReset: aWeekly,
        direct: { email: "owner@example.com", accountKey: "acct1_0123456789abcdef0123456789abcdef", accountLabel: "o•••@example.com" },
      }),
      ...missing(at),
    ],
  };
  const local = [codexEntry({ checkedAt: at, sessionUsed: 34, weeklyUsed: 33, sessionReset: aSession, weeklyReset: aWeekly }), ...missing(at)];

  // Track C-2: remote machines come only from the host's subscribe_fleet_usage feed, as goat2-host serves it: each
  // reading with the route its instance used (an OpenCodex endpoint is "custom").
  const fleetUsage = Object.entries(machines).map(([nodeId, entries]) => ({
    machine: { nodeId, name: nodeId },
    state: "online",
    lastSeenAt: iso(-5_000),
    providers: entries.flatMap((entry) => {
      if (!("usage" in entry)) return [];
      const route = (entry.probe.auth as { endpoint?: string }).endpoint !== undefined ? "custom" : "native";
      return [{ instanceId: entry.instanceId, driver: entry.driver, usage: { ...entry.usage, route } }];
    }),
  }));
  await page.evaluate(({ fleetUsage, local }) => {
    const host = (window as unknown as {
      __goat2FakeHost: {
        serveFleetProviders(byNode: unknown, local: unknown): void;
        serveFleetUsage(machines: unknown): void;
        showFleetSnapshot(snapshot: unknown): void;
      };
    }).__goat2FakeHost;
    host.serveFleetProviders({}, local);
    host.serveFleetUsage(fleetUsage);
    const machine = (nodeId: string, remote: boolean) => ({
      status: { machine: { nodeId, name: nodeId }, state: "online", version: "0.0.0+demo", ...(remote ? { path: "direct" } : {}) },
    });
    host.showFleetSnapshot({ machines: [machine("cc-01", false), ...fleetUsage.map((m) => machine(m.machine.nodeId, true))] });
  }, { fleetUsage, local });

  // The rail button's title names the platform shortcut (⌘U or Ctrl+U); its name is the same everywhere.
  await page.getByRole("button", { name: "Usage", exact: true }).click();
  const usage = page.locator("[data-goat2-usage]");
  await expect(usage.locator('[data-usage-fleet-provider="codex"]')).toBeVisible();
  // Every machine's feed has arrived (the inferred card waits for all of them).
  await expect(usage.locator('[data-usage-machine-pill="cc-08"]')).toBeVisible();
  await expect(usage.locator('[data-usage-machine-pill="mac-studio"]')).toBeVisible();
  await page.mouse.move(720, 900);
  return usage;
}

for (const theme of ["light", "dark"] as const) {
  test("Usage fleet: one OpenCodex account on three machines shows once; unset providers collapse (" + theme + ")", async ({ page }) => {
    const usage = await openFleetUsage(page, theme);
    await page.screenshot({ path: join(out, "usage-fleet-" + theme + ".png") });

    // One host stream for every machine: the page opened no provider stream per remote machine.
    const perMachine = await page.evaluate(() =>
      (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; machine?: unknown }> } }).__goat2FakeHost.received
        .filter((f) => f.type === "subscribe_providers" && f.machine !== undefined).length,
    );
    expect(perMachine).toBe(0);

    // Account A from three OpenCodex machines is one card listing all three; the freshest reading (cc-01) is shown.
    const likely = usage.locator("[data-usage-account-card]").filter({ has: page.locator("[data-usage-account-inferred]") });
    await expect(likely).toHaveCount(1);
    await expect(likely).toContainText("Likely the same account");
    for (const nodeId of ["cc-01", "cc-07", "cc-08"]) {
      await expect(likely.locator('[data-usage-machine-pill="' + nodeId + '"]')).toBeVisible();
    }
    await expect(likely.locator("[data-usage-machine-pill]")).toHaveCount(3);
    await expect(likely).toContainText("66% left");
    await expect(likely.locator("[data-usage-stale-reading]")).toHaveCount(0);

    // Account B (other reset times) stays its own card and says how old its reading is; the direct login stays keyed
    // and never joins the OpenCodex card, even with the same reset times.
    const other = usage.locator("[data-usage-account-card]").filter({ has: page.locator('[data-usage-machine-pill="cc-03"]') });
    await expect(other).toContainText("Unattributed");
    await expect(other.locator("[data-usage-stale-reading]")).toHaveText("No current reading · last read 49m ago");
    const direct = usage.locator("[data-usage-account-card]").filter({ has: page.locator('[data-usage-machine-pill="mac-studio"]') });
    await expect(direct.locator("[data-usage-machine-pill]")).toHaveCount(1);
    await expect(usage.locator('[data-usage-fleet-provider-summary="codex"]')).toHaveText("3 accounts across 5 machines");

    // Claude Code, OpenCode and Pi are installed nowhere: one "Not set up" row instead of three empty rows.
    const sidebar = page.locator("[data-usage-sidebar]");
    for (const kind of ["claude", "opencode", "pi"]) {
      await expect(sidebar.locator('[data-usage-nav-provider="' + kind + '"]')).toHaveCount(0);
    }
    const notSetUp = sidebar.locator("[data-usage-nav-not-set-up]");
    await expect(notSetUp).toContainText("Not set up");
    await expect(notSetUp).toContainText("3");
    await expect(sidebar.locator('[data-usage-nav-provider="codex"]')).toContainText("3");
    // Missing CLIs are not listed per machine as "No reading yet".
    await expect(usage.locator("[data-usage-quiet-providers]")).toHaveCount(0);
    await notSetUp.click();
    await expect(page.locator("[data-goat2-usage]")).toBeHidden();
  });

  test("Usage fleet: 9 Antigravity machines at 0% weekly left fold into 1 inferred account card (" + theme + ")", async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 960 });
    await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), theme);
    await page.goto("/?fake=1");
    await page.waitForFunction(() => "__goat2FakeHost" in window);

    const now = Date.now();
    const iso = (offsetMs: number) => new Date(now + offsetMs).toISOString();
    const baseWeeklyResetMs = Math.floor(now / 60_000) * 60_000 + 37_000 + 2 * 24 * HOUR + 5 * HOUR;
    const agyUsage = (jitterMs: number, ageMs: number) => ({
      providerInstanceId: "antigravity",
      checkedAt: iso(-ageMs),
      route: "native",
      windows: [
        { id: "session", kind: "session", label: "5-hour", usedPercent: 0, resetsAt: null, windowDurationMins: 300 },
        { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 100, resetsAt: new Date(baseWeeklyResetMs + jitterMs).toISOString(), windowDurationMins: 10080 },
      ],
    });
    const localAgy = [{
      instanceId: "antigravity",
      driver: "antigravity",
      enabled: true,
      showInteractionModeToggle: false,
      planMode: { supported: false },
      capabilities: CAPABILITIES,
      probe: { installed: true, version: "2.0.0", cli: "present", status: "ready", auth: { status: "authenticated", canLogout: true }, models: [], checkedAt: iso(-MINUTE) },
      usage: agyUsage(0, MINUTE),
    }];
    const remoteNodes = ["ag-2", "ag-3", "ag-4", "ag-5", "ag-6", "ag-7", "ag-8", "ag-9"];
    const fleetUsage = remoteNodes.map((nodeId, idx) => ({
      machine: { nodeId, name: nodeId },
      state: "online",
      lastSeenAt: iso(-5_000),
      providers: [{
        instanceId: "antigravity",
        driver: "antigravity",
        usage: agyUsage(idx % 2 === 0 ? 0 : 1_000, (idx + 2) * MINUTE),
      }],
    }));
    await page.evaluate(({ fleetUsage, localAgy, remoteNodes }) => {
      const host = (window as unknown as {
        __goat2FakeHost: {
          serveFleetProviders(byNode: unknown, local: unknown): void;
          serveFleetUsage(machines: unknown): void;
          showFleetSnapshot(snapshot: unknown): void;
        };
      }).__goat2FakeHost;
      host.serveFleetProviders({}, localAgy);
      host.serveFleetUsage(fleetUsage);
      const mk = (nodeId: string, remote: boolean) => ({
        status: { machine: { nodeId, name: nodeId }, state: "online", version: "0.0.0+demo", ...(remote ? { path: "direct" } : {}) },
      });
      host.showFleetSnapshot({ machines: [mk("ag-1", false), ...remoteNodes.map((n) => mk(n, true))] });
    }, { fleetUsage, localAgy, remoteNodes });

    await page.getByRole("button", { name: "Usage", exact: true }).click();
    const usage = page.locator("[data-goat2-usage]");
    const section = usage.locator('[data-usage-fleet-provider="antigravity"]');
    await expect(section).toBeVisible();
    await expect(usage.locator('[data-usage-fleet-provider-summary="antigravity"]')).toHaveText("1 account across 9 machines");
    const cards = section.locator("[data-usage-account-card]");
    await expect(cards).toHaveCount(1);
    await expect(cards.first()).toContainText("Likely the same account");
    await expect(cards.first()).toContainText("0% left");
    await page.mouse.move(720, 900);
    await page.screenshot({ path: join(out, "usage-antigravity-dedup-" + theme + ".png") });
  });
}

