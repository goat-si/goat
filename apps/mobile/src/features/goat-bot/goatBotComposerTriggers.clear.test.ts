import { describe, expect, it } from "vite-plus/test";
import { goatBotSuggestions } from "./goatBotComposerTriggers";

describe("mobile bot chat /clear slash command", () => {
  it("offers /clear with action 'clear' at prompt start and dedupes provider /clear", () => {
    const suggestions = goatBotSuggestions(
      { kind: "slash-command", query: "cl", rangeStart: 0, rangeEnd: 3 },
      {
        skills: [],
        threads: [],
        machines: [],
        providerCommands: [{ name: "clear", description: "Provider clear" }],
      },
      { canOpenModel: true, canClear: true },
    );
    expect(suggestions).toEqual([
      {
        id: "command:clear",
        kind: "command",
        label: "/clear",
        description: "Clear context and start a fresh session",
        action: "clear",
      },
    ]);
  });

  it("omits /clear when canClear is false or not at prompt start", () => {
    const midPrompt = goatBotSuggestions(
      { kind: "slash-command", query: "cl", rangeStart: 5, rangeEnd: 8 },
      { skills: [], threads: [], machines: [], providerCommands: [] },
      { canOpenModel: true, canClear: true },
    );
    expect(midPrompt).toEqual([]);
  });
});
