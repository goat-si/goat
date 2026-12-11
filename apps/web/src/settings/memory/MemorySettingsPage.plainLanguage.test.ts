// PR-072: Settings > Memory names its parts in plain words in every shipped language: one name for the Dreaming setting
// (its section title and its toggle say the same), no internal terms (L1, episodic shards, embeddings), and no copy that
// promises a shipped feature or a host capability "yet".
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const translations = join(dirname(fileURLToPath(import.meta.url)), "../../i18n/translations");
const LOCALES = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] as const;
const read = (locale: string, namespace: string): Record<string, string> =>
  JSON.parse(readFileSync(join(translations, locale, namespace + ".json"), "utf8")) as Record<string, string>;

// The Memory settings a person turns on and off, and the page header.
const MEMORY_SETTING_KEYS = [
  "settings.memory.useInConversations",
  "settings.memory.config.dreamTitle",
  "settings.memory.scoped.dreamLabel",
  "settings.memory.scoped.dreamDescription",
  "settings.memory.scoped.retentionLabel",
  "settings.memory.scoped.retentionDescription",
  "settings.memory.scoped.l1ApprovalLabel",
  "settings.memory.scoped.l1ApprovalDescription",
  "settings.memory.scoped.semanticLabel",
  "settings.memory.scoped.semanticDescription",
  "settings.memory.file.dreamInProgress",
] as const;

describe("Memory settings plain-language naming", () => {
  for (const locale of LOCALES) {
    it(`${locale}: one name for Dreaming and no internal memory terms`, () => {
      const memory = read(locale, "settings.memory");
      expect(memory["settings.memory.config.dreamTitle"]).toBe(memory["settings.memory.scoped.dreamLabel"]);
      for (const key of MEMORY_SETTING_KEYS) expect(memory[key], key).not.toMatch(/\bL1\b/u);
    });
  }

  it("en: the settings say daily notes, global memory rules and search by meaning", () => {
    const memory = read("en", "settings.memory");
    for (const key of MEMORY_SETTING_KEYS) {
      expect(memory[key], key).not.toMatch(/\b(?:episodic|shards?|embeddings?|consolidat\w*)\b/iu);
      expect(memory[key], key).not.toMatch(/GOAT memory/u);
    }
  });

  it("en: no copy promises a shipped feature or a host capability yet", () => {
    expect(read("en", "settings.general")["settings.general.related.updatesDescription"]).not.toMatch(/coming soon/iu);
    expect(read("en", "settings.memory")["settings.memory.unavailable"]).not.toMatch(/\byet\b/iu);
  });

  for (const locale of LOCALES) {
    it(`${locale}: Settings > General no longer calls automatic updates future work`, () => {
      const before: Record<string, RegExp> = {
        en: /coming soon/iu, de: /folgen bald/iu, es: /llegarán pronto/iu, fr: /arrivent bientôt/iu, ja: /近日対応予定/u,
        ko: /추후 지원/u, "pt-BR": /chegam em breve/iu, ru: /появятся позже/iu, zh: /即将推出/u,
      };
      expect(read(locale, "settings.general")["settings.general.related.updatesDescription"]).not.toMatch(before[locale]!);
    });
  }
});
