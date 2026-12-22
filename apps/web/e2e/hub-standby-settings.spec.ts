import { expect, test, type Page } from "@playwright/test";

// Settings › Machines › Home › Standby backup (owner 2026-12-22): off by default, details only while on.
async function showFleet(page: Page, copies: string[]) {
  await page.evaluate((standbyCopyNodeIds) => {
    const machine = (nodeId: string, name: string, state: string) => ({
      status: { machine: { nodeId, name }, state, enabled: true },
      work: { running: 0, attention: 0, agents: [] },
    });
    const demo = window as unknown as { __goat2FakeHost: { showFleetSnapshot(snapshot: unknown): void } };
    demo.__goat2FakeHost.showFleetSnapshot({
      machines: [
        machine("studio", "Mac Studio", "online"),
        machine("mini", "Mac mini", "online"),
        machine("laptop", "Travel laptop", "offline"),
      ],
      controlPlane: {
        state: "healthy",
        homeNodeId: "studio",
        leaderNodeId: "studio",
        voterNodeIds: ["studio"],
        learnerNodeIds: ["laptop", "mini"],
        switchableNodeIds: ["mini"],
        standbyCopyNodeIds,
      },
      home: { nodeId: "studio", voterCount: 1, voterNodeIds: ["studio"], healthy: true },
    });
  }, copies);
}

for (const theme of ["light", "dark"] as const) {
  test("standby backup is off by default and shows its details once on (" + theme + ")", async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 1280, height: 1000 });
    await page.emulateMedia({ colorScheme: theme });
    await page.addInitScript((value) => localStorage.setItem("goat2:theme", value), theme);
    await page.goto("/?fake=1");
    await expect(page.getByRole("button", { name: "Account and settings" })).toBeVisible();
    await page.waitForFunction(() => "__goat2FakeHost" in window);
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await showFleet(page, []);
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Machines", exact: true }).click();
    await page.locator('[data-machines-summary-row="home"]').click();

    const section = page.locator("[data-hub-standby]");
    const toggle = section.getByRole("switch", { name: "Automatic standby backup" });
    await expect(toggle).toHaveAttribute("aria-checked", "false");
    await expect(section.locator("[data-hub-standby-status]")).toHaveCount(0);
    await section.scrollIntoViewIfNeeded();
    await page.mouse.move(5, 5);
    await page.screenshot({ path: testInfo.outputPath("standby-off-" + theme + ".png"), animations: "disabled" });

    await toggle.click();
    await expect(section.locator('[data-hub-standby-status="copying"]')).toBeVisible();
    await section.getByRole("combobox", { name: "Copy to" }).selectOption("choose");
    await section.getByRole("checkbox", { name: /Mac mini/ }).check();
    await showFleet(page, ["mini"]);
    await expect(section.locator('[data-hub-standby-status="ready"]')).toContainText("Up to date on Mac mini.");
    await section.locator("[data-hub-standby-status]").scrollIntoViewIfNeeded();
    await page.mouse.move(5, 5);
    await page.screenshot({ path: testInfo.outputPath("standby-on-" + theme + ".png"), animations: "disabled" });

    await toggle.click();
    await expect(section.locator("[data-hub-standby-status]")).toHaveCount(0);
  });
}
