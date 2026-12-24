import { expect, test, type Browser, type Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import { lowContrastText } from "./testing/contrast.ts";

// Recovering an account on a new computer (issue #7089), against the in-page host with the host's account routes answered
// here. GOAT2_SHOT_DIR keeps the screenshots.
const shotDir = process.env.GOAT2_SHOT_DIR;
const HOST = "http://127.0.0.1:41997";
const INVITE = "goat2pen1_eXampleInviteCodeForScreens0000000000";
const FINGERPRINT = "8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F D00D 487D";
type Json = Record<string, unknown>;
type Routes = Record<string, (body: Json) => readonly [number, unknown]>;
type Catalog = Readonly<Record<string, string>>;

const PARTS = ["recovery-dialog", "auth-gate-mesh-join", "replace-progress", "account-replace-row", "blocked-joins", "join-undo", "account-join-dock", "fleet-reset-displaced"]
  .map((name) => "[data-" + name + "]")
  .join(",");
const VIEWS = [
  { locale: "en", scheme: "light" },
  { locale: "en", scheme: "dark" },
  { locale: "ko", scheme: "light" },
  { locale: "ko", scheme: "dark" },
] as const;

const catalog = (locale: string): Catalog => {
  const read = (file: string) =>
    JSON.parse(fs.readFileSync(new URL("../src/i18n/translations/" + locale + "/" + file + ".json", import.meta.url), "utf8")) as Catalog;
  return { ...read("authGate"), ...read("settings.account") };
};

const account = {
  authenticated: true, authGateRequired: false, status: "signed_in", loginUrl: "https://auth.trygoat.ai",
  providers: { google: "enabled", github: "enabled" },
  account: { accountId: "acct_example", email: "owner@example.com", displayName: "Example Owner", provider: "google" },
  meshBound: true,
  earlyAccess: { status: "earlyAccess", relayAllowed: true, tier: "pro", hostsUsed: 2, maxHosts: 15, phonesUsed: 0, maxPhones: 5 },
};
const machine = (nodeId: string, name: string, local = false) => ({
  status: { machine: { nodeId, name }, state: "online", enabled: true, version: "2.1.0", ...(local ? {} : { path: "relay" }) },
  work: { running: 0, attention: 0, agents: [] },
});
const fleet = (home: string, machines: unknown[]) => ({ machines, home: { nodeId: home, voterCount: 1, healthy: true } });
const replace = (phase: string | null, extra: Json = {}) => ({
  active: false, phase, targetNodeId: "new", currentHubNodeId: "old", replacingNodeId: "old", canRetirePrevious: false, error: null, ...extra,
});

async function open(browser: Browser, view: (typeof VIEWS)[number], scene: string, routes: Routes, snapshot?: unknown) {
  const context = await browser.newContext({ locale: view.locale === "ko" ? "ko-KR" : "en-US", colorScheme: view.scheme, viewport: { width: 1280, height: 900 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  const errors: string[] = [];
  page.on("pageerror", (err) => errors.push(err.message));
  await page.route(HOST + "/**", async (route) => {
    const headers = { "access-control-allow-origin": "*", "access-control-allow-headers": "*", "access-control-allow-methods": "*" };
    const request = route.request();
    if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers });
    const answer = routes[new URL(request.url()).pathname.replace("/api/account/", "")];
    const [status, body] = answer ? answer((request.postDataJSON() ?? {}) as Json) : [404, { error: "not_found" }];
    return route.fulfill({ status, headers, contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.goto("/?fake=" + scene);
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2FakeHost?: unknown }).__goat2FakeHost));
  await page.evaluate(
    ({ fleetSnapshot, token, wsUrl }) => {
      // After the page chose its in-page host, so only the HTTP routes go to the answers above.
      (window as unknown as { goat2Host: unknown }).goat2Host = { wsUrl, token: "e2e-token" };
      const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void; serveMachineInvite(s: unknown): void } }).__goat2FakeHost;
      host.serveMachineInvite({ invite: { token, relay: "https://relay.example", expiresAt: new Date(Date.now() + 86_400_000).toISOString() } });
      if (fleetSnapshot) host.showFleetSnapshot(fleetSnapshot);
    },
    { fleetSnapshot: snapshot, token: INVITE, wsUrl: HOST.replace("http", "ws") + "/ws" },
  );
  await expect(page.locator("html")).toHaveAttribute("lang", view.locale);
  return { page, text: catalog(view.locale), done: async () => { expect(errors).toEqual([]); await context.close(); } };
}

const openAccountSettings = async (page: Page) => {
  await page.locator('[data-settings-nav] [data-settings-path="/settings/account"], [data-settings-nav] button').filter({ hasText: /^(Account|계정)$/ }).first().click();
  await expect(page.locator('[data-settings-page="account"]')).toBeVisible();
};

for (const view of VIEWS) {
  const suffix = view.locale + "-" + view.scheme;
  const shoot = async (page: Page, name: string, selector?: string) => {
    // Every surface has to stay inside its own box in both languages.
    if (selector) {
      const box = page.locator(selector).first();
      await expect(box).toBeVisible();
      expect(await box.evaluate((el) => el.scrollWidth - el.clientWidth), name + " overflows sideways").toBeLessThanOrEqual(1);
    }
    expect(await lowContrastText(page, PARTS, "[data-recovery-dialog] .goat2-modal-body, [data-replace-progress]"), name).toEqual([]);
    if (shotDir) await page.screenshot({ path: path.join(shotDir, name + "-" + suffix + ".png"), animations: "disabled" });
  };

  test("sign-out guard and replacement wizard " + suffix, async ({ browser }) => {
    const { page, text, done } = await open(browser, view, "settings-general", { status: () => [200, account] }, fleet("new", [machine("new", "MacBook Pro", true)]));
    await openAccountSettings(page);
    await page.locator("[data-account-sign-out]").click();
    const guard = page.locator('[data-recovery-dialog="sign-out-guard"]');
    await expect(guard).toContainText(text["settings.account.recovery.guardApprover"] ?? "");
    await expect(guard).toContainText(text["settings.account.recovery.guardHub"] ?? "");
    await shoot(page, "1a-sign-out-guard", '[data-recovery-dialog="sign-out-guard"]');
    await page.locator("[data-sign-out-replace]").click();
    await expect(page.locator("[data-replace-wizard-token]")).toHaveText(INVITE);
    await shoot(page, "1b-replace-wizard", '[data-recovery-dialog="replace-computer"]');
    await page.keyboard.press("Escape");
    await expect(page.locator("[data-recovery-dialog]")).toHaveCount(0);
    await done();
  });

  test("the guide on the old computer, from the request to signing out " + suffix, async ({ browser }) => {
    const moves: Json[] = [];
    const routes: Routes = {
      status: () => [200, account],
      "/api/fleet/home": (body) => (moves.push(body), [200, { homeNodeId: "new", handoverPending: true }]),
      logout: () => [200, { ...account, authenticated: false, account: null, status: "anonymous", meshBound: false }],
    };
    const old = machine("old", "Old MacBook", true);
    const fresh = machine("new", "MacBook Pro");
    const guided = (home: string, machines: unknown[]) => ({
      ...fleet(home, machines),
      controlPlane: { state: "healthy", homeNodeId: home, voterNodeIds: [home], switchableNodeIds: home === "old" && machines.length > 1 ? ["new"] : [] },
    });
    const { page, done } = await open(browser, view, "account-join-dock", routes, guided("old", [old]));
    const report = (snapshot: unknown, hub: string | null) =>
      page.evaluate(([fleetSnapshot, nodeId]) => {
        const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void; servePoolOwner(s: unknown): void } }).__goat2FakeHost;
        host.showFleetSnapshot(fleetSnapshot);
        host.servePoolOwner({ v: 1, clusterId: "c1", generation: "3", rosterRevision: "1", nodeId: nodeId ?? "new", phase: nodeId === null ? "preparing" : "ready", roster: { "old/goat": "goat" } });
      }, [snapshot, hub] as const);
    await report(guided("old", [old]), "old");
    await page.getByRole("button", { name: /^(Account and settings|계정 및 설정)$/ }).click();
    await page.getByRole("menuitem", { name: /^(Settings|설정)$/ }).click();
    await openAccountSettings(page);
    await page.locator("[data-account-replace-computer]").click();
    const guide = page.locator('[data-recovery-dialog="replace-computer"]');
    // The request is drawn inside the guide: in the corner it would lie under the backdrop, and this press would miss it.
    await expect(guide.locator("[data-admission-hint]")).toBeVisible();
    await expect(page.locator("[data-admission-hint]")).toHaveCount(1);
    await shoot(page, "7a-guide-request", '[data-recovery-dialog="replace-computer"]');
    await guide.locator('[data-admission-action="allow"]').click();
    await expect(guide.locator("[data-admission-hint]")).toHaveCount(0);
    await report(guided("old", [old, fresh]), "old");
    await expect(guide.locator('[data-guide-step="connect"]')).toHaveAttribute("data-state", "done");
    await shoot(page, "7b-guide-move-hub", '[data-recovery-dialog="replace-computer"]');
    await guide.locator("[data-guide-move-hub]").click();
    await expect.poll(() => moves).toEqual([{ nodeId: "new", confirmSwitch: true }]);
    await report(guided("new", [old, fresh]), null);
    await expect(guide.locator('[data-guide-hub="moving"]')).toBeVisible();
    await expect(guide.locator("[data-guide-sign-out]")).toHaveCount(0);
    await report(guided("new", [old, fresh]), "new");
    await expect(guide.locator("[data-guide-sign-out]")).toBeVisible();
    await shoot(page, "7c-guide-sign-out", '[data-recovery-dialog="replace-computer"]');
    await done();
  });

  test("waiting join, denial countdown and fleet reset " + suffix, async ({ browser }) => {
    let armed = false;
    const resets: Json[] = [];
    const routes: Routes = {
      "replace-device/status": () => [200, replace(armed ? "armed" : null, { replacingNodeId: null, active: armed })],
      "replace-device/arm": () => ((armed = true), [200, replace("armed", { replacingNodeId: null, active: true })]),
      "replace-device/cancel": () => ((armed = false), [200, replace("cancelled", { replacingNodeId: null })]),
      login: () => [200, { deviceCode: "e2e-device", userCode: "8HZE-9X0V", verificationUri: "https://auth.trygoat.ai/device?code=8HZE-9X0V", expiresInSec: 600, intent: "fleet_reset" }],
      "fleet/reset": (body) => (resets.push(body), [428, { error: "fleet_reset_waiting" }]),
      "join/cancel": () => [200, {}],
    };
    const { page, text, done } = await open(browser, view, "auth-gate-mesh-waiting", routes);
    await page.context().route("https://auth.trygoat.ai/**", (route) => route.fulfill({ body: "confirm" }));
    await expect(page.locator("[data-mesh-join-invite-input]")).toBeVisible();
    await page.locator("[data-mesh-join-make-hub]").check();
    await expect(page.locator("[data-mesh-join-make-hub]")).toBeChecked();
    await shoot(page, "2a-waiting-ladder", "[data-mesh-join-surface]");
    await page.locator("[data-mesh-join-fleet-reset]").click();
    await shoot(page, "2b-fleet-reset-explain", '[data-recovery-dialog="fleet-reset"]');
    const popup = page.waitForEvent("popup");
    await page.locator("[data-fleet-reset-start]").click();
    await (await popup).close();
    await page.locator("[data-fleet-reset-phrase]").fill("RESET FLEET");
    await shoot(page, "2c-fleet-reset-confirm", '[data-recovery-dialog="fleet-reset"]');
    await page.locator("[data-fleet-reset-submit]").click();
    await expect(page.locator("[data-fleet-reset-waiting]")).toHaveText(text["authGate.recovery.resetWaiting"] ?? "");
    await expect.poll(() => resets.length).toBeGreaterThan(1);
    expect(resets[1]).toEqual(resets[0]);
    expect(armed, "the armed Hub move is withdrawn before the reset").toBe(false);
    await shoot(page, "2d-fleet-reset-waiting", '[data-recovery-dialog="fleet-reset"]');
    await page.locator("[data-fleet-reset-cancel]").click();
    await expect(page.locator("[data-recovery-dialog]")).toHaveCount(0);
    await done();

    const refused = await open(browser, view, "settings-general", {
      status: () => [200, { ...account, authenticated: false, account: null, status: "anonymous", meshBound: false,
        meshJoin: { state: "refused", targetMeshId: "okba5czyc4rerrylhwwstw46om", refusalCode: "denied_by_member", deniedUntilMs: Date.now() + 898_000, canRetry: true, listedHostCount: 2, fleetResetSupported: false } }],
      "replace-device/status": () => [200, replace(null, { replacingNodeId: null })],
    });
    await openAccountSettings(refused.page);
    const timer = refused.page.locator("[data-mesh-join-denied-timer]");
    const before = await timer.textContent();
    await expect(timer).not.toHaveText(before ?? "");
    await expect(refused.page.locator("[data-mesh-join-fleet-id]")).toHaveText("okba5czyc4rerrylhwwstw46om");
    await refused.page.locator("[data-mesh-join-surface]").scrollIntoViewIfNeeded();
    await shoot(refused.page, "2e-denied-countdown-support", "[data-mesh-join-surface]");
    await refused.done();
  });

  test("admission card, Undo and blocked computers " + suffix, async ({ browser }) => {
    let denied: unknown[] = [];
    const routes: Routes = {
      status: () => [200, account],
      denied: () => [200, { denied }],
      "denied/clear": () => ((denied = []), [200, { cleared: true }]),
    };
    const { page, done } = await open(browser, view, "account-join-dock", routes);
    const dock = page.locator("[data-account-join-dock]");
    await expect(dock.locator("[data-admission-hint]")).toBeVisible();
    await shoot(page, "3a-admission-card", "[data-account-join-dock]");
    denied = [{ id: "8D65 E213", fingerprint: FINGERPRINT, name: "MacBook Pro (Work)", deniedUntilMs: Date.now() + 900_000, strikes: 1 }];
    await dock.locator('[data-admission-action="deny"]').click();
    await expect(dock.locator('[data-join-undo][data-state="offered"]')).toContainText(view.locale === "ko" ? "15분" : "15 min");
    await shoot(page, "3b-undo-bar", "[data-account-join-dock]");
    await dock.locator('[data-join-undo-action="undo"]').click();
    await expect(dock.locator('[data-join-undo][data-state="undone"]')).toBeVisible();
    await done();

    denied = [{ id: "8D65 E213", fingerprint: FINGERPRINT, name: "MacBook Pro (Work)", deniedUntilMs: Date.now() + 7_200_000, strikes: 2 }];
    const settings = await open(browser, view, "settings-general", routes, fleet("old", [machine("new", "MacBook Pro", true), machine("old", "Mac mini")]));
    await openAccountSettings(settings.page);
    const blocked = settings.page.locator("[data-blocked-joins]");
    await blocked.scrollIntoViewIfNeeded();
    await shoot(settings.page, "3c-blocked-computers", "[data-blocked-joins]");
    await blocked.locator("[data-unblock-join]").click();
    await expect(blocked).toHaveCount(0);
    await settings.done();
  });

  test("replacement progress, its end and the displaced notice " + suffix, async ({ browser }) => {
    let current = replace("replicating_copy", { active: true });
    const routes: Routes = {
      status: () => [200, { ...account, fleetResetDisplaced: { displacedAtMs: Date.UTC(2026, 11, 24, 3, 0), actorNodeName: "Studio Mac" } }],
      "replace-device/status": () => [200, current],
    };
    const { page, done } = await open(browser, view, "settings-general", routes, fleet("new", [machine("new", "MacBook Pro", true), machine("old", "Old MacBook"), machine("third", "Mac mini")]));
    await openAccountSettings(page);
    await expect(page.locator('[data-settings-page="account"] [data-fleet-reset-displaced]')).toContainText("Studio Mac");
    await expect(page.locator("[data-fleet-reset-displaced]"), "shown once").toHaveCount(1);
    await shoot(page, "4a-displaced-banner", "[data-fleet-reset-displaced]");
    const card = page.locator("[data-replace-progress]");
    await expect(card.locator('[data-replace-step="replicating_copy"]')).toHaveAttribute("data-state", "current");
    await card.scrollIntoViewIfNeeded();
    await shoot(page, "4b-replace-progress", "[data-replace-progress]");
    current = replace("completed", { currentHubNodeId: "new", canRetirePrevious: true });
    await expect(card.locator('[data-replace-retire="old"]')).toBeVisible();
    await card.scrollIntoViewIfNeeded();
    await shoot(page, "4c-replace-completed", "[data-replace-progress]");
    await card.locator("[data-replace-retire]").click();
    await expect(page.locator('[data-decommission-dialog="old"]')).toBeVisible();
    await done();
  });
}
