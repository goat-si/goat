import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

// A phone tells the person where to pair on the computer: Settings › Machines › Devices that can connect › Pair a device.
// The desktop shows those four labels in the person's language, so every client must name them in the same words (#5638:
// German sent people to a page that does not exist). The desktop's translations are the source.
const repo = join(fileURLToPath(import.meta.url), "..", "..");
const LOCALES = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] as const;
type Locale = (typeof LOCALES)[number];
const PATH_LABELS = ["nav.settings", "settings.section.machines", "settings.devices.title", "settings.devices.pairDevice"] as const;

const read = (...path: string[]): string => readFileSync(join(repo, ...path), "utf8");

function webTexts(locale: Locale): Record<string, string> {
  const dir = ["apps", "web", "src", "i18n", "translations", locale];
  return Object.assign({}, ...readdirSync(join(repo, ...dir)).filter((name) => name.endsWith(".json")).map((name) => JSON.parse(read(...dir, name)) as object)) as Record<string, string>;
}

function androidTexts(locale: Locale): string[] {
  const folder = "values" + (locale === "en" ? "" : locale === "pt-BR" ? "-pt-rBR" : "-" + locale);
  const dir = ["apps", "mobile-android", "app", "src", "main", "res", folder];
  return readdirSync(join(repo, ...dir))
    .filter((name) => name.endsWith(".xml"))
    .flatMap((name) => [...read(...dir, name).matchAll(/<(?:string|item)\b[^>]*>([^<]*)</gu)].map((match) => (match[1] as string).replaceAll("\\'", "'")));
}

const iosStrings = (JSON.parse(read("apps", "mobile-ios", "Resources", "Localizable.xcstrings")) as {
  readonly strings: Record<string, { readonly localizations?: Record<string, { readonly stringUnit?: { readonly value: string } }> }>;
}).strings;

/** Texts that name a page three levels deep. Pairing is the only one the phones describe that way. */
const routes = (texts: readonly string[]): string[] => texts.filter((text) => (text.match(/›/gu) ?? []).length >= 3);

describe("pairing instructions name the desktop's own labels", () => {
  for (const locale of LOCALES) {
    it(locale, () => {
      const web = webTexts(locale);
      const expected = PATH_LABELS.map((key) => web[key] ?? "missing " + key).join(" › ");
      const clients = {
        web: [web["onboardingDiag.machine_unlisted.guidance"] ?? ""],
        android: routes(androidTexts(locale)),
        ios: routes(Object.values(iosStrings).map((entry) => entry.localizations?.[locale]?.stringUnit?.value ?? "")),
      };
      for (const [client, texts] of Object.entries(clients)) {
        assert.ok(texts.length > 0, client + " has no pairing instructions in " + locale);
        assert.deepEqual(texts.filter((text) => !text.includes(expected)), [], client + " must say " + expected);
      }
    });
  }
});
