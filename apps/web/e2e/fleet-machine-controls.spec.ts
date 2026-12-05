import { expect, test } from "@playwright/test";

test("Fleet and Machines use authoritative remote controls", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.goto("/?fake=1");
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
    host.showFleetSnapshot({ machines: [
      { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" } },
      { status: { machine: { nodeId: "remote", name: "Remote" }, state: "offline", enabled: true, link: { phase: "reconnecting", reason: "timeout", retryAt: 1800000000000 } } },
    ] });
  });
  await page.getByRole("button", { name: "Fleet", exact: true }).click();
  const row = page.locator('[data-fleet-machine-row="remote"]');
  await expect(row.getByRole("switch", { name: "Enable Remote" })).toHaveAttribute("aria-checked", "true");
  await row.getByRole("switch", { name: "Enable Remote" }).click();
  await expect(row.getByRole("switch", { name: "Enable Remote" })).toHaveAttribute("aria-checked", "false");
  await row.getByRole("switch", { name: "Enable Remote" }).click();
  await expect(row.getByRole("switch", { name: "Enable Remote" })).toHaveAttribute("aria-checked", "true");
  await row.getByRole("button", { name: "Retry now" }).click();
  const frames = await page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<Record<string, unknown>> } }).__goat2FakeHost.received.filter((f) => f.type === "set_machine_enabled" || f.type === "retry_machine"));
  expect(frames.map(({ type, machine, enabled }) => ({ type, machine, ...(enabled === undefined ? {} : { enabled }) }))).toEqual([
    { type: "set_machine_enabled", machine: { nodeId: "remote", name: "Remote" }, enabled: false },
    { type: "set_machine_enabled", machine: { nodeId: "remote", name: "Remote" }, enabled: true },
    { type: "retry_machine", machine: { nodeId: "remote", name: "Remote" } },
  ]);
  await row.getByRole("button", { name: "Settings…" }).click();
  const settingsSwitch = page.locator('[data-settings-page="machines"]').getByRole("switch", { name: "Enable Remote" });
  await expect(settingsSwitch).toBeVisible();
  await settingsSwitch.click();
  await expect(settingsSwitch).toHaveAttribute("aria-checked", "false");
  const last = await page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<Record<string, unknown>> } }).__goat2FakeHost.received.filter((f) => f.type === "set_machine_enabled").at(-1));
  expect(last).toMatchObject({ machine: { nodeId: "remote", name: "Remote" }, enabled: false });
});

test("selecting a disabled remote does not open it", async ({ page }) => {
  await page.goto("/?fake=1");
  await page.evaluate(() => (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost.showFleetSnapshot({ machines: [
    { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" } },
    { status: { machine: { nodeId: "disabled", name: "Disabled" }, state: "offline", enabled: false, link: { phase: "idle" } } },
  ] }));
  await page.getByRole("button", { name: "Fleet", exact: true }).click();
  const row = page.locator('[data-fleet-machine-row="disabled"]');
  await row.click();
  await row.getByRole("button", { name: "Settings…" }).click();
  await expect(page.locator('[data-settings-page="machines"]').getByRole("switch", { name: "Enable Disabled" })).toHaveAttribute("aria-checked", "false");
  const frames = await page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; machine?: { nodeId: string } }> } }).__goat2FakeHost.received.filter((f) => (f.type === "open_machine" || f.type === "set_machine_interest") && f.machine?.nodeId === "disabled"));
  expect(frames).toEqual([]);
});
