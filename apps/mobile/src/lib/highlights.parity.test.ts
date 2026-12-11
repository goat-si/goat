import { withEmbeddedScripts as clientMerge } from "@goat2/client";
import {
  EMBEDDED_SCRIPT_TOKEN_CASES,
  scenarioPairs,
  scenarioTokenize,
} from "@goat2/client/testing/embeddedScriptTokens";
import { embeddedScripts, withEmbeddedScripts as v1Merge } from "@goat2/client-runtime/work-log/embedded-scripts";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("expo", () => ({ requireOptionalNativeModule: () => null }));

const { highlightCommand } = await import("./highlights");

// The phone colors shell commands with the same @goat2/client merge the web timeline uses
// (apps/web/src/v1/seam/goat2/timeline/embeddedScriptTokens.test.ts runs the same scenario).
describe("phone embedded-script tokens", () => {
  it("uses the one @goat2/client merge", () => {
    expect(v1Merge).toBe(clientMerge);
  });

  for (const scenario of EMBEDDED_SCRIPT_TOKEN_CASES) {
    it("matches the shared scenario: " + scenario.name, () => {
      const lines = clientMerge(
        scenario.code,
        scenarioTokenize(scenario.code, "shellscript"),
        scenario.embedded,
        scenarioTokenize,
      );
      expect(scenarioPairs(lines)).toEqual(scenario.expected);
    });
  }

  it("finds the scenario's scripts with the parser highlightCommand runs", () => {
    for (const scenario of EMBEDDED_SCRIPT_TOKEN_CASES.filter(({ embedded }) => embedded[0]?.language !== "unknown")) {
      expect(embeddedScripts(scenario.code)).toEqual(scenario.embedded);
    }
  });

  it("keeps every character of a command with an embedded script, line by line, without the native highlighter", () => {
    for (const scenario of EMBEDDED_SCRIPT_TOKEN_CASES) {
      const lines = highlightCommand(scenario.code, "shellscript", "dark");
      expect(lines.map((line) => line.map((token) => token.content).join(""))).toEqual(scenario.code.split(/\r?\n/u));
    }
  });
});
