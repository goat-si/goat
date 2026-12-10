// Committed catalogs, so forks and offline installs never reach GT's CDN. English is the source.
// Metro bundles every catalog, but only the one GT asks for is decoded, after startup. Plain
// require() with literal paths keeps Metro's static resolution and needs no async-require runtime.
type Catalog = Record<string, string>;

const CATALOGS: Readonly<Record<string, () => Catalog>> = {
  es: () => require("./translations/es.json") as Catalog,
  zh: () => require("./translations/zh.json") as Catalog,
  "pt-BR": () => require("./translations/pt-BR.json") as Catalog,
  fr: () => require("./translations/fr.json") as Catalog,
  de: () => require("./translations/de.json") as Catalog,
  ja: () => require("./translations/ja.json") as Catalog,
  ko: () => require("./translations/ko.json") as Catalog,
  ru: () => require("./translations/ru.json") as Catalog,
};

/** The committed catalog for a locale, decoded on first request; English and unknown locales have none. */
export async function loadLocaleTranslations(locale: string): Promise<Catalog> {
  return CATALOGS[locale]?.() ?? {};
}
