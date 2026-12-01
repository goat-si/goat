// R-E: Fleet (Paper M7) against the fake host: the rail's Machines button opens Fleet, the graph and the Machines table
// show this device's sample, and the shot sits beside the board for the side-by-side check (docs/PAPER.md).
import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

test("Fleet Table tab shows this device from the host's fleet feed", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  const screen = page.locator("[data-fleet-screen]");
  await expect(screen.getByRole("heading", { name: "Fleet" })).toBeVisible();
  await expect(screen.getByRole("status").first()).toHaveText("1 online · 2 running");
  const table = screen.getByRole("table");
  await expect(table.getByRole("row")).toHaveCount(2);
  const row = table.getByRole("row").nth(1);
  await expect(row).toContainText("This device");
  await expect(row.locator("[data-fleet-running]")).toHaveText("2");
  await expect(row).toContainText("31%"); // load 0.31 per core
  await expect(row).toContainText("56%"); // 9 of 16 GiB
  await expect(row).toContainText("59%"); // 582 of 994 GiB used
  await expect(page.locator("[data-fleet-sidebar]")).toContainText("This machine · 2 running");
  await page.screenshot({ path: join(out, "fleet-m7.png") });
});

test("Fleet Analysis tab shows this device's telemetry (Paper M7a-W)", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  await page.getByRole("tab", { name: "Analysis" }).click();
  const analysis = page.locator("[data-fleet-analysis]");
  await expect(analysis.getByRole("heading", { name: "Fleet" })).toBeVisible();
  await expect(analysis.getByRole("status")).toHaveText("2 running");
  await expect(analysis).toContainText("HOTTEST");
  await expect(analysis).toContainText("HOSTS 1/1");
  // Need-you counts come with R-C3: a dash until then.
  await expect(analysis.getByRole("region", { name: "Threads" })).toContainText("NEED YOU—");
  const host = analysis.locator("[data-fleet-host]");
  await expect(host).toHaveCount(1);
  await expect(host).toContainText("This device");
  await expect(host).toContainText("23%"); // CPU
  await expect(host).toContainText("56%"); // memory
  await expect(host).toContainText("0.3"); // load per core
  await page.screenshot({ path: join(out, "fleet-m7a.png") });
  // The tab is remembered: leaving Fleet and coming back opens Analysis again.
  await page.getByTitle("Threads", { exact: true }).first().click();
  await page.getByTitle("Fleet").click();
  await expect(page.locator("[data-fleet-analysis]")).toBeVisible();
  // Table brings the table back.
  await page.getByRole("tab", { name: "Table" }).click();
  await expect(page.locator("[data-fleet-screen]").getByRole("table")).toBeVisible();
});

test("a refusal after a snapshot shows its reason and the machine as last known", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  const screen = page.locator("[data-fleet-screen]");
  await expect(screen.getByRole("status").first()).toHaveText("1 online · 2 running");
  // The fake host turns the feed off as goat2-host does when the device id becomes unusable.
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost?: { refuseFleet(reason: string): void } }).__goat2FakeHost;
    if (!host) throw new Error("fake host handle missing");
    host.refuseFleet("this machine's device id cannot be read");
  });
  await expect(screen.getByRole("status").first()).toHaveText("Last known · this machine's device id cannot be read");
  // The connection is open: the machines say last known, not reconnecting.
  await expect(page.locator("[data-fleet-sidebar]")).toContainText("This machine · Last known");
  await expect(page.locator("[data-fleet-screen]")).not.toContainText("Reconnecting");
  // The last-known running count is dimmed like the bars (slice D1).
  await expect(page.locator("[data-fleet-running]")).toHaveCSS("opacity", "0.55");
});

test("Settings › Machines (Paper M1): a Fleet row's Settings… opens this machine's page", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  await page.locator("[data-fleet-screen]").getByRole("button", { name: "Settings…" }).click();
  const settings = page.locator('[data-settings-page="machines"]');
  await expect(settings.getByRole("heading", { name: "This device" })).toBeVisible();
  await expect(settings.getByRole("status")).toHaveText("Online · This machine · GOAT 0.0.0+demo");
  await expect(settings).toContainText("Running2");
  // Need-you counts come with R-C3: unknown is a dash, never a measured 0.
  await expect(settings).toContainText("Waiting on you—");
  await expect(settings).toContainText("Memory free7 GBof 16 GB");
  await expect(settings).toContainText("Load31%per core");
  // Host-gated controls stay honestly Planned; phone notifications and details are live.
  for (const id of ["machines-run-agents", "machines-connect", "machines-pairing", "machines-add"]) {
    await expect(page.locator(`[data-planned-tag="${id}"]`)).toBeVisible();
  }
  await expect(page.locator('[data-planned-tag="machines-phone-notifications"]')).toHaveCount(0);
  await expect(page.locator('[data-planned-tag="machines-details"]')).toHaveCount(0);
  await expect(settings.getByRole("switch").first()).toHaveAttribute("aria-disabled", "true");
  await expect(settings.getByRole("switch")).toHaveCount(3);
  const phoneNotifSwitch = settings.getByRole("switch").nth(2);
  await expect(phoneNotifSwitch).not.toHaveAttribute("aria-disabled", "true");
  await expect(settings.getByRole("button", { name: /Pair and revoke devices/ }).first()).toBeDisabled();
  await expect(settings.getByRole("button", { name: /Add a machine over SSH/ })).toBeDisabled();
  const detailsButton = settings.locator("[data-machine-details] button").first();
  await expect(detailsButton).toBeEnabled();
  await detailsButton.click();
  await expect(settings.locator("[data-machine-details-panel]")).toBeVisible();
  // No sample paired devices from the board: only the line that pairing comes later.
  await expect(settings).toContainText("Pairing phones and computers comes with a later GOAT 2 update.");
  await expect(settings).not.toContainText("iPhone");
  await page.screenshot({ path: join(out, "settings-machines-m1.png") });
});

test("identity alerts (R-D): Fleet warns in red, Trust asks first, Settings › Machines forgets a device", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  await expect(page.locator("[data-fleet-screen]").getByRole("status").first()).toHaveText("1 online · 2 running");
  type Host = { raiseIdentityAlerts(): void; received: ReadonlyArray<Record<string, unknown>> };
  await page.evaluate(() => (window as unknown as { __goat2FakeHost: Host }).__goat2FakeHost.raiseIdentityAlerts());
  const sent = (type: string) => page.evaluate((t) => (window as unknown as { __goat2FakeHost: Host }).__goat2FakeHost.received
    .filter((f) => f.type === t).map(({ reqId: _r, clientRequestId: _c, ...rest }) => rest), type);
  const security = page.locator("[data-fleet-security]");
  await expect(security.locator("[data-identity-alert]")).toHaveCount(2);
  const held = security.locator('[data-identity-alert="bbbbbbbbbbbbbbbbbbbbbbbbbb:identity"]');
  await expect(held).toContainText("Refused: the device id it named is bound to another Pen node");
  await expect(held).toContainText("It says it is Mac mini.");
  // A security notice: red, never needs-you blue.
  await expect(held.locator("[aria-hidden]").first()).toHaveCSS("background-color", "rgb(220, 38, 38)");
  // Trust asks first; Cancel sends nothing.
  await held.getByRole("button", { name: "Trust this machine" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toContainText('Trust this machine as "Mac mini"?');
  await expect(dialog).toContainText("(device 5d1c2a64-3f0e-4c8e-9a52-1b2c3d4e5f60)");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  expect(await sent("trust_machine")).toEqual([]);
  await held.getByRole("button", { name: "Trust this machine" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
  await expect.poll(() => sent("trust_machine")).toEqual([
    { type: "trust_machine", penNodeId: "bbbbbbbbbbbbbbbbbbbbbbbbbb", deviceId: "5d1c2a64-3f0e-4c8e-9a52-1b2c3d4e5f60" }]);
  // The demo host answers not_available; the refusal shows on the alert.
  await expect(held.getByRole("alert")).toHaveText("Remote machines are not available in this demo.");
  await page.screenshot({ path: join(out, "fleet-identity-alert.png") });
  // Without a holder there is no trust: the recovery is the replaced machine's own row in Machine settings.
  const holderless = security.locator('[data-identity-alert="aaaaaaaaaaaaaaaaaaaaaaaaaa:identity"]');
  await expect(holderless.getByRole("button", { name: "Trust this machine" })).toHaveCount(0);
  await holderless.getByRole("button", { name: "Machine settings…" }).click();
  const settings = page.locator('[data-settings-page="machines"]');
  await expect(settings.getByRole("heading", { name: "Unknown machine" })).toBeVisible();
  await expect(settings.getByRole("status")).toHaveText("Not paired · Pen node aaaaaaaaaaaaaaaaaaaaaaaaaa");
  await expect(settings).toContainText("Refused: this Pen node named a different device id before");
  // The holder's row carries the alert; its page offers Trust and Forget device.
  const mini = settings.getByRole("button", { name: /^Mac mini/ });
  await expect(mini).toContainText("Claimed by an unknown machine");
  await mini.click();
  await expect(settings.getByRole("heading", { name: "Mac mini" })).toBeVisible();
  await expect(settings.locator("[data-identity-alert]")).toHaveCount(1);
  // One action state per host: the refusal of the Trust sent from Fleet shows here too.
  await expect(settings.locator("[data-identity-alert]").getByRole("alert")).toHaveText("Remote machines are not available in this demo.");
  await settings.getByRole("button", { name: "Forget device…" }).click();
  await expect(page.getByRole("alertdialog")).toContainText('Forget "Mac mini"?');
  await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
  await expect.poll(() => sent("forget_machine")).toEqual([{ type: "forget_machine", nodeId: "5d1c2a64-3f0e-4c8e-9a52-1b2c3d4e5f60" }]);
  await expect(settings).toContainText("Remote machines are not available in this demo.");
  // This machine is never forgotten from its own page.
  await settings.getByRole("button", { name: /^This device/ }).click();
  await expect(settings.getByRole("button", { name: "Forget device…" })).toHaveCount(0);
  await page.screenshot({ path: join(out, "settings-machines-identity.png") });
});

test("Pair a device (R-D phones): QR, the phone's code, accept, decline, remove", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  type Host = { servePhones(): void; scanPhoneInvite(name: string, platform: string, code: string): void; received: ReadonlyArray<Record<string, unknown>> };
  const sent = (type: string) => page.evaluate((t) => (window as unknown as { __goat2FakeHost: Host }).__goat2FakeHost.received
    .filter((f) => f.type === t).map(({ reqId: _r, clientRequestId: _c, ...rest }) => rest), type);
  await page.getByTitle("Fleet").click();
  await page.locator("[data-fleet-screen]").getByRole("button", { name: "Settings…" }).click();
  const settings = page.locator('[data-settings-page="machines"]');
  // A host without phones: the board's controls stay Planned.
  await expect(page.locator('[data-planned-tag="machines-pairing"]')).toBeVisible();
  expect(await sent("subscribe_phones")).toEqual([]);
  await page.evaluate(() => (window as unknown as { __goat2FakeHost: Host }).__goat2FakeHost.servePhones());
  const devices = settings.locator("[data-phones]");
  await expect(devices).toContainText("0 of 8");
  await expect(devices).toContainText("No paired devices.");
  await expect(page.locator('[data-planned-tag="machines-pairing"]')).toHaveCount(0);
  // Pair a device: a QR with its countdown; the phone scans it and waits with its code.
  await devices.getByRole("button", { name: "Pair a device" }).click();
  const invite = devices.locator("[data-phone-invite]");
  await expect(invite.locator("svg title")).toHaveText("Pairing QR code");
  await expect(invite.getByRole("timer")).toContainText("Expires in 9:5");
  await page.evaluate(() => (window as unknown as { __goat2FakeHost: Host }).__goat2FakeHost.scanPhoneInvite("Jun's iPhone", "iOS", "482913"));
  await expect(invite).toHaveCount(0);
  const waiting = devices.locator("[data-phone-pairing]");
  await expect(waiting).toContainText("Jun's iPhone wants to connect");
  await expect(waiting.getByLabel("Pairing code")).toHaveText("482 913");
  await page.screenshot({ path: join(out, "settings-machines-pairing.png") });
  await waiting.getByRole("button", { name: "Accept" }).click();
  const phone = devices.locator("[data-phone]");
  await expect(phone).toContainText("Jun's iPhone");
  await expect(phone).toContainText("iOS · Connected now");
  await expect(devices).toContainText("1 of 8");
  expect((await sent("answer_phone_pairing")).map((f) => f.accept)).toEqual([true]);
  // A second phone, declined: nothing is listed and the outcome is said.
  await devices.getByRole("button", { name: "Pair a device" }).click();
  await page.evaluate(() => (window as unknown as { __goat2FakeHost: Host }).__goat2FakeHost.scanPhoneInvite("Old iPad", "iPadOS", "135790"));
  await devices.locator("[data-phone-pairing]").getByRole("button", { name: "Decline" }).click();
  await expect(devices.getByRole("alert")).toHaveText("Declined. The phone was not paired.");
  await expect(phone).toHaveCount(1);
  // Remove asks first; one remove_phones frame with the phone's id.
  await phone.getByRole("button", { name: "Remove…" }).click();
  await expect(page.getByRole("alertdialog")).toContainText('Remove "Jun\'s iPhone"?');
  await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
  await expect(phone).toHaveCount(0);
  const removed = await sent("remove_phones");
  expect(removed).toHaveLength(1);
  expect((removed[0]!.phoneIds as string[])).toHaveLength(1);
  // The two QRs above were scanned, so neither was cancelled (that would end the phone's pairing as expired).
  expect(await sent("cancel_phone_invite")).toEqual([]);
  // Cancel takes the QR back on the host (cancel_phone_invite, R-D b50a725e173).
  await devices.getByRole("button", { name: "Pair a device" }).click();
  await devices.locator("[data-phone-invite]").getByRole("button", { name: "Cancel" }).click();
  await expect(devices.locator("[data-phone-invite]")).toHaveCount(0);
  await expect.poll(async () => (await sent("cancel_phone_invite")).length).toBe(1);
  // Leaving the page with a QR on screen cancels it too.
  await devices.getByRole("button", { name: "Pair a device" }).click();
  await expect(devices.locator("[data-phone-invite]")).toBeVisible();
  await page.getByTitle("Fleet").click();
  await expect.poll(async () => (await sent("cancel_phone_invite")).length).toBe(2);
  const cancelled = (await sent("cancel_phone_invite")).map((f) => f.inviteId);
  expect(new Set(cancelled).size).toBe(2);
});

test("G27: 100% and 7% fit on one line and the three bars stay aligned, light and dark", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/?fake=1");
    await page.getByTitle("Fleet").click();
    await page.evaluate(() => (window as unknown as { __goat2FakeHost: { showFleetRows(rows: unknown[]): void } }).__goat2FakeHost
      .showFleetRows([{ name: "Full Mac", loadPerCore: 1, memoryShare: 1 }, { name: "Quiet Mac", loadPerCore: 0.07, memoryShare: 0.07 }]));
    const rows = page.locator("[data-fleet-screen]").getByRole("table").getByRole("row");
    await expect(rows).toHaveCount(3);
    await expect(rows.nth(1).locator("[data-fleet-percent]")).toHaveText(["100%", "100%", "100%"]);
    await expect(rows.nth(2).locator("[data-fleet-percent]")).toHaveText(["7%", "7%", "7%"]);
    // One line each (line height 17), and each column's label starts where the other row's does.
    const boxes = async (i: number) => Promise.all((await rows.nth(i).locator("[data-fleet-percent]").all()).map(async (l) => (await l.boundingBox())!));
    const [full, quiet] = [await boxes(1), await boxes(2)];
    for (const b of [...full, ...quiet]) expect(b.height).toBeLessThanOrEqual(17);
    full.forEach((b, i) => { expect(b.x).toBe(quiet[i]!.x); expect(b.width).toBe(quiet[i]!.width); });
    await page.locator("[data-fleet-screen]").getByRole("table").screenshot({ path: join(out, `fleet-g27-${scheme}.png`) });
  }
});
