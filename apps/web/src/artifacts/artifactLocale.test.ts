import { describe, expect, it } from "vitest";
import ko from "../i18n/translations/ko/artifacts.json";
import en from "../i18n/translations/en/artifacts.json";
import ja from "../i18n/translations/ja/artifacts.json";
import zh from "../i18n/translations/zh/artifacts.json";
import de from "../i18n/translations/de/artifacts.json";
import es from "../i18n/translations/es/artifacts.json";
import fr from "../i18n/translations/fr/artifacts.json";
import pt from "../i18n/translations/pt-BR/artifacts.json";
import ru from "../i18n/translations/ru/artifacts.json";

describe("artifact terminology", () => {
  it("keeps the catalog terminology consistent", () => {
    for (const [locale, catalog, canonical, forbidden] of [
      ["en", en, "artifact", /artefact/i], ["ko", ko, "아티팩트", /산출물|결과물/],
      ["ja", ja, "アーティファクト", /成果物/], ["zh", zh, "产物", /制品|工件/],
      ["de", de, "artefakt", /artifakt/i], ["es", es, "artefacto", /artif(i|e)cto/i],
      ["fr", fr, "artefact", /artéfact|artifact/i], ["pt-BR", pt, "artefato", /artefacto|artifact/i],
      ["ru", ru, "артефакт", /артифакт/i],
    ] as const) {
      expect(Object.values(catalog).join(" ").toLowerCase(), locale).toContain(canonical);
      expect(Object.entries(catalog).filter(([, value]) => forbidden.test(value)), locale).toEqual([]);
    }
  });
  it.each([1, 3])("uses count-neutral delete confirmation for %i versions", (count) => {
    const message = en["artifacts.actions.deleteConfirm"].replace("{title}", "Design notes").replace("{count}", String(count));
    expect(message).toBe(`Delete “Design notes” and all of its versions?\n\nVersions: ${count}. Files saved to the project stay.`);
  });
  it("uses 기기 consistently for machines in Korean", () => {
    expect(Object.entries(ko).filter(([, value]) => /머신|컴퓨터/.test(value))).toEqual([]);
  });
});
