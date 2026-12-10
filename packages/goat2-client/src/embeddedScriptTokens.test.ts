import { describe, expect, it } from "vitest";
import { withEmbeddedScripts } from "./embeddedScriptTokens.ts";
import {
  EMBEDDED_SCRIPT_TOKEN_CASES,
  scenarioOffsetsCover,
  scenarioPairs,
  scenarioTokenize,
} from "./testing/embeddedScriptTokensScenario.ts";

describe("withEmbeddedScripts", () => {
  for (const scenario of EMBEDDED_SCRIPT_TOKEN_CASES) {
    it(scenario.name, () => {
      const lines = withEmbeddedScripts(
        scenario.code,
        scenarioTokenize(scenario.code, "shellscript"),
        scenario.embedded,
        scenarioTokenize,
      );
      expect(scenarioPairs(lines)).toEqual(scenario.expected);
      expect(scenarioOffsetsCover(scenario.code, lines)).toBe(true);
    });
  }

  it("returns the command's own lines untouched when nothing is embedded", () => {
    const lines = scenarioTokenize("ls -la", "shellscript");
    expect(withEmbeddedScripts("ls -la", lines, [], scenarioTokenize)).toBe(lines);
  });
});
