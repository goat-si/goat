import { beforeAll, describe, expect, it } from "vitest";
import { loadWebLocale, SUPPORTED_WEB_LOCALES } from "./index.ts";
import { localizeWorkLabel } from "./workLabels.ts";

describe("localizeWorkLabel", () => {
  beforeAll(async () => {
    await Promise.all(SUPPORTED_WEB_LOCALES.map((locale) => loadWebLocale(locale)));
  });

  it("keeps file names, queries and app names with spaces", () => {
    expect(localizeWorkLabel("Read My Notes/Plan B.pdf", "ko")).toBe("My Notes/Plan B.pdf 읽음");
    expect(localizeWorkLabel("Searched import { t } from in web", "ko")).toBe("web에서 import { t } from 검색");
    expect(localizeWorkLabel("Open Visual Studio Code", "ko")).toBe("Visual Studio Code 열기");
  });

  it("returns a title the builders did not write unchanged", () => {
    for (const title of [
      "",
      "toString",
      "__proto__",
      "Read the config and summarize it",
      "Read the config in src/app.ts",
      "Reading through the logs, then fixing the test",
      "Searched for usages of useWebT",
      "Searched the repository for usages",
      "Searched files for TODO comments",
      "Listed all open issues",
      "Created a helper for dates",
      "Edited the header, read a.ts",
      "Changed 3 files in the parser",
      "Failed to launch the dev server: port in use",
      "Failed to read a GOAT thread again",
      "Press the save button",
      "Open the settings page",
      "Click at the top, then wait",
      "Run a script that cleans up",
      "Retrying in a moment.",
      "mcp__linear__create_issue",
      "GitHub tool call failed",
      "코드 읽기",
    ]) {
      for (const locale of SUPPORTED_WEB_LOCALES) expect(localizeWorkLabel(title, locale)).toBe(title);
    }
  });
});
