import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { describe, expect, it } from "vite-plus/test";

import en from "./translations/en.json";
import ko from "./translations/ko.json";
import ru from "./translations/ru.json";
import { fallbackTranslate } from "./safeGT";

describe("fallbackTranslate", () => {
  it("interpolates simple placeholders and preserves escaped literals", () => {
    expect(fallbackTranslate("Showing {machine}", { machine: "Studio" })).toBe("Showing Studio");
    expect(fallbackTranslate("Literal '{raw}' and ''{value}''", { value: "ok" })).toBe(
      "Literal {raw} and 'ok'",
    );
  });

  it("evaluates English ICU plural branches and # substitution for counts 0, 1, 2, 5, and 21", () => {
    const template =
      "{count, plural, one {No thread is running on your # machine.} other {No thread is running on your # machines.}}";
    expect(fallbackTranslate(template, { count: 0 })).toBe(
      "No thread is running on your 0 machines.",
    );
    expect(fallbackTranslate(template, { count: 1 })).toBe(
      "No thread is running on your 1 machine.",
    );
    expect(fallbackTranslate(template, { count: 2 })).toBe(
      "No thread is running on your 2 machines.",
    );
    expect(fallbackTranslate(template, { count: 5 })).toBe(
      "No thread is running on your 5 machines.",
    );
    expect(fallbackTranslate(template, { count: 21 })).toBe(
      "No thread is running on your 21 machines.",
    );
  });

  it("supports exact =0/=1 selectors and nested placeholders inside plural branches", () => {
    const template =
      "{count, plural, =0 {No files on {host}} one {# file on {host}} other {# files on {host}}}";
    expect(fallbackTranslate(template, { count: 0, host: "mac" })).toBe("No files on mac");
    expect(fallbackTranslate(template, { count: 1, host: "mac" })).toBe("1 file on mac");
    expect(fallbackTranslate(template, { count: 3, host: "mac" })).toBe("3 files on mac");
  });

  it("handles contractions inside plural branches, negative -1, and ignores empty strings", () => {
    const contraction = "{count, plural, one {It's # file} other {They're # files}}";
    expect(fallbackTranslate(contraction, { count: 1 })).toBe("It's 1 file");
    expect(fallbackTranslate(contraction, { count: 2 })).toBe("They're 2 files");
    expect(fallbackTranslate(contraction, { count: -1 })).toBe("It's -1 file");
    expect(fallbackTranslate(contraction, { count: "" })).toBe(contraction);
    expect(fallbackTranslate(contraction, { count: "   " })).toBe(contraction);
  });
});

describe("ICU plural catalog formatting across locales", () => {
  it("formats Russian one/few/many/21 categories and English/Korean catalogs via generaltranslation", () => {
    const source =
      "{count, plural, one {# launch on SSH hosts as last reported} other {# launches on SSH hosts as last reported}}";
    const key = hashSource({ source, dataFormat: "ICU" });
    const ruTemplate = (ru as Record<string, string>)[key]!;
    const enTemplate = (en as Record<string, string>)[key]!;
    const koTemplate = (ko as Record<string, string>)[key]!;

    expect(formatMessage(ruTemplate, { locales: "ru", variables: { count: 1 } })).toBe(
      "1 запуск на SSH-хостах по последним данным",
    );
    expect(formatMessage(ruTemplate, { locales: "ru", variables: { count: 2 } })).toBe(
      "2 запуска на SSH-хостах по последним данным",
    );
    expect(formatMessage(ruTemplate, { locales: "ru", variables: { count: 5 } })).toBe(
      "5 запусков на SSH-хостах по последним данным",
    );
    expect(formatMessage(ruTemplate, { locales: "ru", variables: { count: 21 } })).toBe(
      "21 запуск на SSH-хостах по последним данным",
    );

    expect(formatMessage(enTemplate, { locales: "en", variables: { count: 1 } })).toBe(
      "1 launch on SSH hosts as last reported",
    );
    expect(formatMessage(enTemplate, { locales: "en", variables: { count: 2 } })).toBe(
      "2 launches on SSH hosts as last reported",
    );
    expect(formatMessage(koTemplate, { locales: "ko", variables: { count: 5 } })).toBe(
      "마지막 보고 기준 SSH 호스트 실행 5건",
    );

    const subagentSource = "{count, plural, one {# subagent} other {# subagents}}";
    const subagentKey = hashSource({ source: subagentSource, dataFormat: "ICU" });
    const ruSubagent = (ru as Record<string, string>)[subagentKey]!;
    expect(formatMessage(ruSubagent, { locales: "ru", variables: { count: 1 } })).toBe(
      "1 субагент",
    );
    expect(formatMessage(ruSubagent, { locales: "ru", variables: { count: 2 } })).toBe(
      "2 субагента",
    );
    expect(formatMessage(ruSubagent, { locales: "ru", variables: { count: 5 } })).toBe(
      "5 субагентов",
    );
    expect(formatMessage(ruSubagent, { locales: "ru", variables: { count: 21 } })).toBe(
      "21 субагент",
    );
  });
});
