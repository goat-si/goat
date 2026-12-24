// #6402 evidence: Routines > Defaults > Public webhook address in Light and Dark on the fake host: unset, a refused
// entry, saved, then cleared. Screenshots go to the lane scratch folder (SHOT_PREFIX names a before/after set).
import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

const shots = process.env.HOME + "/.cache/goat2/scratch/webhook-stage2/shots";
const prefix = process.env.SHOT_PREFIX ?? "after";
mkdirSync(shots, { recursive: true });

for (const theme of ["light", "dark"] as const) {
  test("public webhook address " + theme, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 1500 });
    await page.emulateMedia({ colorScheme: theme });
    await page.goto("/?fake=1");
    await page.getByRole("button", { name: "Routines", exact: true }).first().click();
    await page.locator("[data-routines-defaults-toggle]").click();
    const sheet = page.locator("[data-routines-defaults-sheet]");
    await expect(sheet).toBeVisible();
    const shot = (name: string) => sheet.screenshot({ path: shots + "/" + prefix + "-" + name + "-" + theme + ".png" });
    if (prefix === "before") {
      await shot("defaults");
      return;
    }
    const card = page.locator("[data-public-webhook-address]");
    await expect(card).toHaveAttribute("data-public-webhook-address", "live");
    const cardShot = (name: string) => card.screenshot({ path: shots + "/" + prefix + "-" + name + "-" + theme + ".png" });
    await shot("defaults");
    await cardShot("unset");

    const input = card.getByLabel("Address", { exact: true });
    await input.fill("http://hooks.example.com");
    await card.getByRole("button", { name: "Save", exact: true }).click();
    await expect(card.getByRole("alert")).toBeVisible();
    await cardShot("error");

    await input.fill("https://hooks.example.com");
    await expect(card.locator("[data-public-webhook-preview]")).toHaveText("https://hooks.example.com/v1/hooks/<id>");
    await card.getByRole("button", { name: "Save", exact: true }).click();
    await expect(card.getByRole("status")).toHaveText("Address saved.");
    await cardShot("saved");

    await card.getByRole("button", { name: "Clear", exact: true }).click();
    await expect(card.getByRole("status")).toHaveText("Address cleared.");
    await expect(input).toHaveValue("");
  });
}
