// PRD part6 complete condition 4 (goat2_p6_i18n_web): Settings > General > Language switches GOAT 2's own strings in the
// rail and Settings to each of GOAT 1's 9 languages (v1 apps/web/gt.config.json:2-3 @916b5ccc), loading that language's
// GOAT 2 catalog on first use (src/i18n/index.ts). Screenshots: e2e/.results/language9-<locale>.png.
import * as fs from "node:fs";
import { expect, test, type Page } from "@playwright/test";

type Catalog = Record<string, string>;
// A language's GOAT 2 catalog: the domain files in src/i18n/translations/<locale>/ merged, as translations/<locale>.ts does.
const catalog = (locale: string): Catalog => {
  const dir = new URL("../src/i18n/translations/" + locale + "/", import.meta.url);
  const files = fs.readdirSync(dir).filter((file) => file.endsWith(".json")).sort();
  return Object.assign({}, ...files.map((file) => JSON.parse(fs.readFileSync(new URL(file, dir), "utf8")) as Catalog)) as Catalog;
};
// GOAT 1's lifted catalog (hash keys), for rows the lifted v1 components render through gt-react.
const v1Catalog = (locale: string): Catalog =>
  JSON.parse(fs.readFileSync(new URL("../src/i18n/lifted-translations/" + locale + ".json", import.meta.url), "utf8")) as Catalog;
const v1Text = (locale: string, english: string): string => {
  const hash = Object.entries(v1Catalog("en")).find(([, text]) => text === english)?.[0];
  if (!hash) throw new Error("GOAT 1 catalog has no " + english);
  return locale === "en" ? english : (v1Catalog(locale)[hash] ?? english);
};

// The picker shows each language in its own name (v1 client-runtime/locales.ts nativeLanguageName).
const LANGUAGES: ReadonlyArray<readonly [locale: string, option: string]> = [
  ["de", "Deutsch"],
  ["es", "Español"],
  ["fr", "Français"],
  ["ja", "日本語"],
  ["ko", "한국어"],
  ["pt-BR", "Português (Brasil)"],
  ["ru", "Русский"],
  ["zh", "中文（简体）"],
  ["en", "English"],
];

const general = (page: Page) => page.locator('[data-settings-page="general"]');
const languageRow = (page: Page) => general(page).locator("#language");

async function choose(page: Page, option: string) {
  await languageRow(page).getByRole("combobox").click();
  await page.getByRole("option", { name: option, exact: true }).click();
  await expect(languageRow(page).getByRole("combobox")).toContainText(option);
}

test("each of the 9 languages shows the rail and Settings in that language", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 11, 5, 12, 0, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=settings-general");
  const english = catalog("en");
  await expect(page.getByRole("button", { name: english["nav.threads"], exact: true })).toBeVisible();

  for (const [locale, option] of LANGUAGES) {
    const strings = catalog(locale);
    await choose(page, option);
    await expect(page.locator("html")).toHaveAttribute("lang", locale);
    // Rail: GOAT 2's destinations and the account trigger.
    await expect(page.getByRole("button", { name: strings["nav.threads"], exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: strings["rail.account.triggerAria"], exact: true })).toBeVisible();
    // Settings: GOAT 2's navigation (search field, sections) and the top bar breadcrumb.
    await expect(page.getByPlaceholder(strings["settings.nav.searchPlaceholder"], { exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: strings["settings.section.appearance"], exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: strings["settings.section.archivedThreads"], exact: true })).toBeVisible();
    // The General page itself (cycle 2: its lead line and section headings came off English literals).
    await expect(general(page)).toContainText(strings["settings.lead.general"]);
    await expect(general(page)).toContainText(strings["settings.general.reading.sectionTitle"]);
    // A lifted GOAT 1 row whose title comes from the settings search registry (useTranslatedSearchableSetting).
    await expect(general(page)).toContainText(v1Text(locale, "Tool calls in chat"));
    await page.screenshot({ path: "e2e/.results/language9-" + locale + ".png" });
  }
});
