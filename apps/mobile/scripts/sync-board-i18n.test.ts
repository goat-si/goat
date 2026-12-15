import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vite-plus/test";
import { hashSource } from "generaltranslation/id";
import { contexts, locales, syncBoardI18n, translations, validateTranslation } from "./sync-board-i18n.mts";

const row = [
  "Hello {name}",
  "안녕 {name}",
  "こんにちは {name}",
  "你好 {name}",
  "Hallo {name}",
  "Hola {name}",
  "Bonjour {name}",
  "Olá {name}",
  "Привет {name}",
] as const;

function withCatalogs(run: (root: string) => void) {
  const root = mkdtempSync(join(tmpdir(), "board-i18n-"));
  try {
    mkdirSync(join(root, "src/i18n/translations"), { recursive: true });
    writeFileSync(join(root, "gt.config.json"), JSON.stringify({ defaultLocale: "en", locales }));
    for (const locale of ["en", ...locales]) {
      writeFileSync(
        join(root, `src/i18n/translations/${locale}.json`),
        '{\n  "z": "old",\n  "a": "first"\n}\n',
      );
    }
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

describe("board i18n sync", () => {
  it("rejects empty, English copies, markers and mismatched ICU placeholders", () => {
    expect(() => validateTranslation("Hello {name}", "ko", "  ")).toThrow(/empty/);
    expect(() => validateTranslation("Hello {name}", "ko", "Hello {name}")).toThrow(/English copy/);
    for (const marker of ["TODO", "TBD", "FIXME", "[[", "XXX"]) {
      expect(() => validateTranslation("Hello {name}", "ko", `${marker} {name}`)).toThrow(/marker/);
    }
    expect(() => validateTranslation("Hello {name}", "ko", "안녕 {other}")).toThrow(
      /placeholder mismatch/,
    );
    expect(() =>
      validateTranslation("Show all outcomes", "es", "Mostrar todos los resultados"),
    ).not.toThrow();
  });

  it("rejects collisions between sources and against the existing English catalog before writing", () =>
    withCatalogs((root) => {
      expect(() =>
        syncBoardI18n(root, false, [row, ["Different", ...row.slice(1)]], () => "same"),
      ).toThrow(/Hash collision/);
      const path = join(root, "src/i18n/translations/en.json");
      const before = readFileSync(path, "utf8");
      expect(() => syncBoardI18n(root, false, [row], () => "a")).toThrow(/English hash collision/);
      expect(readFileSync(path, "utf8")).toBe(before);
    }));

  it("rejects a missing configured locale before writing", () =>
    withCatalogs((root) => {
      writeFileSync(
        join(root, "gt.config.json"),
        JSON.stringify({ defaultLocale: "en", locales: locales.slice(1) }),
      );
      expect(() => syncBoardI18n(root, false, [row])).toThrow(/Missing locale.*ko/);
    }));

  it("checks without writing, preserves existing values, sorts keys and is idempotent", () =>
    withCatalogs((root) => {
      const path = join(root, "src/i18n/translations/ko.json");
      writeFileSync(path, '{\n  "z": "old",\n  "id": "기존 번역",\n  "a": "first"\n}\n');
      const before = readFileSync(path, "utf8");
      expect(syncBoardI18n(root, true, [row], () => "id").changed).toHaveLength(9);
      expect(readFileSync(path, "utf8")).toBe(before);
      const first = syncBoardI18n(root, false, [row], () => "id");
      expect(first.kept).toContain("ko: Hello {name} (id)");
      expect(readFileSync(path, "utf8")).toBe(
        '{\n  "a": "first",\n  "id": "기존 번역",\n  "z": "old"\n}\n',
      );
      expect(syncBoardI18n(root, false, [row], () => "id").changed).toEqual([]);
      expect(syncBoardI18n(root, true, [row], () => "id").changed).toEqual([]);
    }));
});

describe("board divider context", () => {
  it("keys the board's New divider apart from the app's create-new New", () => {
    const newRow = translations.find(([source]) => source === "New");
    expect(contexts.New).toBe("boardDivider");
    withCatalogs((root) => {
      const bare = hashSource({ source: "New", dataFormat: "ICU" });
      for (const locale of ["en", ...locales]) {
        const path = join(root, `src/i18n/translations/${locale}.json`);
        writeFileSync(path, JSON.stringify({ [bare]: locale === "en" ? "New" : "create-new" }, null, 2) + "\n");
      }
      syncBoardI18n(root, false, newRow ? [newRow] : []);
      const divider = hashSource({ source: "New", context: "boardDivider", dataFormat: "ICU" });
      const ko = JSON.parse(readFileSync(join(root, "src/i18n/translations/ko.json"), "utf8"));
      expect(ko[bare]).toBe("create-new");
      expect(ko[divider]).toBe("새 항목");
    });
  });
});
