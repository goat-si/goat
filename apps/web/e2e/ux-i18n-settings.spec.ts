import { expect, test } from "@playwright/test";

test("first run follows the system language", async ({ browser }) => {
  const context = await browser.newContext({ locale: "ko-KR", viewport: { width: 768, height: 900 } });
  const page = await context.newPage();
  await page.goto("/?fake=settings-general");
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  await context.close();
});

test("an old full settings record with English stays English after upgrade", async ({ browser }) => {
  const context = await browser.newContext({ locale: "ko-KR" });
  const page = await context.newPage();
  await page.goto("/?fake=settings-general");
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  const format = page.getByRole("combobox", { name: "시간 표시 형식" });
  await format.click();
  await page.getByRole("option", { name: "24시간제" }).click();
  await format.click();
  await page.getByRole("option", { name: "시스템 기본값", exact: true }).click();
  const oldRecord = await page.evaluate(() => {
    const key = "goat2:v1-client-settings";
    const full = JSON.parse(localStorage.getItem(key)!);
    full.language = "en";
    localStorage.setItem(key, JSON.stringify(full));
    return full;
  });
  expect(Object.keys(oldRecord).length).toBeGreaterThan(20);
  expect(oldRecord.timestampFormat).toBe("locale");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await context.close();
});

test("an unrelated settings change keeps an absent language following the system", async ({ browser }) => {
  const context = await browser.newContext({ locale: "ko-KR" });
  await context.addInitScript(() => {
    if (!localStorage.getItem("goat2:v1-client-settings")) {
      localStorage.setItem("goat2:v1-client-settings", JSON.stringify({ timestampFormat: "locale" }));
    }
  });
  const page = await context.newPage();
  await page.goto("/?fake=settings-general");
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  await page.getByRole("combobox", { name: "시간 표시 형식" }).click();
  await page.getByRole("option", { name: "24시간제" }).click();
  const saved = await page.evaluate(() => JSON.parse(localStorage.getItem("goat2:v1-client-settings")!));
  expect(saved.timestampFormat).toBe("24-hour");
  expect(saved.language === undefined || saved.language === "system").toBe(true);
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  await context.close();
});

test("explicitly selecting English persists across reload on a Korean system", async ({ browser }) => {
  const context = await browser.newContext({ locale: "ko-KR" });
  const page = await context.newPage();
  await page.goto("/?fake=settings-general");
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  await page.locator('[data-settings-page="general"] #language').getByRole("combobox").click();
  await page.getByRole("option", { name: "English", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("goat2:v1-client-settings")!).language)).toBe("en");
  await context.close();
});

test("system language follows a browser language change", async ({ page }) => {
  await page.goto("/?fake=settings-general");
  await page.locator('[data-settings-page="general"] #language').getByRole("combobox").click();
  await page.getByRole("option", { name: "System default", exact: true }).click();
  await page.evaluate(() => {
    Object.defineProperty(navigator, "languages", { configurable: true, value: ["ko-KR"] });
    window.dispatchEvent(new Event("languagechange"));
  });
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
});

test("provider detail header changes language while mounted", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  const header = page.locator("[data-provider-state]").first();
  await expect(header).toContainText("checked");
  await page.evaluate(() => { document.documentElement.lang = "ko"; });
  await expect(header).toContainText("확인함");
});

test("Korean snooze time uses the same localized format as its preview", async ({ page }) => {
  await page.goto("/?fake=settings-general");
  await page.locator('[data-settings-page="general"] #language').getByRole("combobox").click();
  await page.getByRole("option", { name: "한국어", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  const snooze = page.locator("#snooze-options");
  await snooze.scrollIntoViewIfNeeded();
  const time = snooze.locator("[data-snooze-time]").first();
  await expect(time.getByRole("combobox", { name: "오전 또는 오후" })).toHaveValue("12");
  await expect(time.getByRole("combobox", { name: "시", exact: true })).toHaveValue("18");
  await expect(time.getByRole("combobox", { name: "분", exact: true })).toHaveValue("00");
  const shown = await time.evaluate((element) => Array.from(element.childNodes).map((child) => child instanceof HTMLSelectElement ? child.selectedOptions[0]?.textContent : child.textContent).join(""));
  expect(shown.replaceAll("\u202f", " ")).toBe("오후 6:00");
  await time.getByRole("combobox", { name: "분", exact: true }).selectOption("30");
  await expect(time.getByRole("combobox", { name: "분", exact: true })).toHaveValue("30");
  await time.getByRole("combobox", { name: "오전 또는 오후" }).selectOption("0");
  await expect(time.getByRole("combobox", { name: "시", exact: true })).toHaveValue("06");
});

test("English snooze time keeps its familiar format", async ({ page }) => {
  await page.goto("/?fake=settings-general");
  const time = page.locator("[data-snooze-time]").first();
  await expect(time.getByRole("combobox", { name: "Hour" })).toHaveValue("18");
  const shown = await time.evaluate((element) => Array.from(element.childNodes).map((child) => child instanceof HTMLSelectElement ? child.selectedOptions[0]?.textContent : child.textContent).join(""));
  expect(shown.replaceAll("\u202f", " ")).toBe("6:00 PM");
});

test("first-run preferences explain Full access", async ({ page }) => {
  await page.goto("/e2e/support/welcome/");
  await page.getByRole("button", { name: "Use without an account" }).click();
  await page.locator('[data-onboarding-step="j0"]').getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Just this computer" }).click();
  const providers = page.getByRole("region", { name: "Connect your agents" });
  await providers.getByLabel("Agent").selectOption("codex");
  await providers.getByLabel("Model").selectOption("gpt-6.1-terra");
  await providers.getByRole("button", { name: "Use as default and continue" }).click();
  await expect(page.locator("[data-welcome-preferences]")).toContainText("New threads start with Full access. Change it using the access control in the composer.");
});
