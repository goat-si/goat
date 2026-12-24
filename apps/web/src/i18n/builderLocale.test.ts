// Catalog and the composer menus are cached on their inputs by React Compiler, so the page language has to be one of
// them: a builder that read only the global locale would keep the old language's words after a switch.
import { beforeAll, expect, it } from "vitest";
import { buildSlashCommandItems } from "../composer/composerSkillSlashSources.ts";
import { catalog } from "../providers/view.ts";
import { loadWebLocale, webT } from "./index.ts";

beforeAll(async () => { await loadWebLocale("ko"); });

it("words the provider catalog's badges in the locale it is given", () => {
  const badges = (locale: "en" | "ko") => catalog([], [], [], "all", "", [], locale).map((row) => row.badge);
  expect(badges("ko")).toContain(webT("providers.badge.notInBuild", undefined, "ko"));
  expect(badges("en")).toContain(webT("providers.badge.notInBuild", undefined, "en"));
  expect(badges("ko")).not.toEqual(badges("en"));
});

it("words the slash commands in the locale they are given", () => {
  const words = (locale: "en" | "ko") => buildSlashCommandItems({ query: "", sideChatAvailable: true, canFork: true, locale }).map((row) => row.description);
  expect(words("ko")).toContain(webT("composer.slashModel", undefined, "ko"));
  expect(words("ko")).not.toEqual(words("en"));
});
