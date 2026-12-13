import test from "node:test";
import assert from "node:assert/strict";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  checkCatalogNonEmptyAndKeys,
  checkLocaleCatalogBindings,
  checkLocaleSetParity,
  checkMobileI18nParity,
} from "./mobile-i18n.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");

test("detects Web vs Mobile locale set drift", () => {
  const web = { defaultLocale: "en", locales: ["de", "es", "fr"] };
  assert.deepEqual(checkLocaleSetParity(web, { defaultLocale: "en", locales: ["fr", "de", "es"] }), []);
  assert.deepEqual(checkLocaleSetParity(web, { defaultLocale: "ko", locales: ["de", "es", "ja"] }), [
    "defaultLocale drift: web=en, mobile=ko",
    "mobile gt.config.json is missing web locale en",
    "mobile gt.config.json is missing web locale fr",
    "mobile gt.config.json has extra locale ja not in web",
    "mobile gt.config.json has extra locale ko not in web",
  ]);
});

test("detects missing, extra, or miswired require targets in mobile localeCatalogs.ts", () => {
  const cfg = { defaultLocale: "en", locales: ["es", "pt-BR", "ko"] };
  const clean = [
    "const CATALOGS: Readonly<Record<string, () => Catalog>> = {",
    '  es: () => require("./translations/es.json") as Catalog,',
    '  "pt-BR": () => require("./translations/pt-BR.json") as Catalog,',
    '  ko: () => require("./translations/ko.json") as Catalog,',
    "};",
  ].join("\n");
  assert.deepEqual(checkLocaleCatalogBindings(cfg, clean), []);

  const broken = [
    "const CATALOGS = {",
    '  es: () => require("./translations/es.json"),',
    '  "pt-BR": () => require("./translations/es.json"),',
    '  // ko: () => require("./translations/ko.json"),',
    '  fr: () => require("./translations/fr.json"),',
    "};",
  ].join("\n");
  assert.deepEqual(checkLocaleCatalogBindings(cfg, broken), [
    "miswired CATALOGS binding for pt-BR: expected ./translations/pt-BR.json, got ./translations/es.json",
    "missing CATALOGS binding for locale ko in apps/mobile/src/i18n/localeCatalogs.ts",
    "extra CATALOGS binding for locale fr not in mobile gt.config.json",
  ]);
});

test("detects missing, extra, or empty values in mobile translation catalogs", () => {
  const en = { a: "Hello", b: "World", c: "Done" };
  assert.deepEqual(checkCatalogNonEmptyAndKeys("ko", en, { a: "안녕", b: "세계", c: "완료" }), []);
  assert.deepEqual(checkCatalogNonEmptyAndKeys("ko", en, { a: "   ", b: 123, d: "추가" }), [
    "empty or non-string mobile ko key a",
    "empty or non-string mobile ko key b",
    "missing mobile ko key c",
    "extra mobile ko key d (not in en)",
  ]);
  assert.deepEqual(checkCatalogNonEmptyAndKeys("ko", en, null), ["missing mobile translation file for ko"]);
});

test("live repository mobile i18n matches Web's 9 locales with clean bindings and non-empty catalogs", () => {
  const report = checkMobileI18nParity(repoRoot);
  assert.deepEqual([...report.locales].sort(), ["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]);
  assert.ok(report.keyCount > 0);
  assert.deepEqual(report.problems, [], report.problems.join("\n"));
});
