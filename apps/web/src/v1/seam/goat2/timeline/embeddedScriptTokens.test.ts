import { readFileSync } from "node:fs";
import { withEmbeddedScripts as clientMerge } from "@goat2/client";
import {
  EMBEDDED_SCRIPT_TOKEN_CASES,
  scenarioPairs,
  scenarioTokenize,
} from "@goat2/client/testing/embeddedScriptTokens";
import { embeddedScripts, withEmbeddedScripts as v1Merge } from "@goat2/client-runtime/work-log/embedded-scripts";
import { describe, expect, it } from "vitest";

import { withEmbeddedScripts } from "./embeddedScriptTokens";

describe("web timeline embedded-script tokens", () => {
  it("is the one @goat2/client merge, also behind the lazily loaded v1 parser module", () => {
    expect(withEmbeddedScripts).toBe(clientMerge);
    expect(v1Merge).toBe(clientMerge);
  });

  for (const scenario of EMBEDDED_SCRIPT_TOKEN_CASES) {
    it("matches the shared scenario: " + scenario.name, () => {
      const lines = withEmbeddedScripts(
        scenario.code,
        scenarioTokenize(scenario.code, "shellscript"),
        scenario.embedded,
        scenarioTokenize,
      );
      expect(scenarioPairs(lines)).toEqual(scenario.expected);
    });
  }

  it("finds the scenario's scripts with the parser ShellCommandBlock loads", () => {
    for (const scenario of EMBEDDED_SCRIPT_TOKEN_CASES.filter(({ embedded }) => embedded[0]?.language !== "unknown")) {
      expect(embeddedScripts(scenario.code)).toEqual(scenario.embedded);
    }
  });

  // Bundle guard (P3 Cut 1): a static import of the parser module from HighlightedTokens puts the unbash shell parser
  // (about 95 kB minified) back into the entry chunk, because ShellCommandBlock's lazy import of it stops splitting.
  it("keeps HighlightedTokens off the shell parser module", () => {
    const source = readFileSync(new URL("../../../components/chat/HighlightedTokens.tsx", import.meta.url), "utf8");
    expect(source).not.toContain("work-log/embedded-scripts");
    expect(source).toContain("~/seam/goat2/timeline/embeddedScriptTokens");
  });
});
