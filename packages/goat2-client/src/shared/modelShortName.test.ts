import { describe, expect, it } from "vitest";
import { resolveModelShortName } from "./modelShortName.ts";

describe("resolveModelShortName", () => {
  // GOAT 1's modelShortName table, reached through the driver whose native families match.
  it.each([
    ["Claude Opus 5.5", "claudeAgent", "Opus 5.5"],
    ["GPT-6.1-Sol", "codex", "6.1 Sol"],
    ["GPT 6.0 Astra", "codex", "6.0 Astra"],
    ["Grok 4 Pro", undefined, undefined],
    ["Claude Opus 5.5", undefined, "Opus 5.5"],
    ["NVIDIA: Nemotron 3 Super", undefined, "Nemotron 3 Super"],
    ["GPT-5.5", "codex", undefined],
    ["Gemini 3.1 Pro", "antigravity", "3.1 Pro"],
    ["Gemini 3.1 Pro", undefined, undefined],
    ["GPT-6.1-mini", undefined, undefined],
    ["Claude ", "claudeAgent", undefined],
    ["Unknown Model", undefined, undefined],
  ] as const)("derives %s for driver %s as %s", (name, driver, expected) => {
    expect(resolveModelShortName({ name }, driver)).toBe(expected);
  });

  it.each([
    ["codex", "GPT-6.1-Sol", "6.1 Sol"],
    ["claudeAgent", "Claude Opus 5.5", "Opus 5.5"],
    ["claudeCloud", "Claude Opus 5.5", "Opus 5.5"],
    ["grok", "Grok 4 Pro", "4 Pro"],
    ["cursor", "Grok 4 Pro", undefined],
    ["cursorCloud", "Grok 4 Pro", undefined],
    ["antigravity", "Gemini 3.1 Pro", "3.1 Pro"],
    ["muse", "Muse 1 Pro", "1 Pro"],
    ["opencode", "Grok 4 Pro", undefined],
    ["pi", "Gemini 3.1 Pro", undefined],
    ["acpRegistry", "GPT-5.5", undefined],
    ["devinCloud", "Grok 4 Pro", undefined],
    [undefined, "Claude Opus 5.5", "Opus 5.5"],
  ])("resolves %s model %s as %s", (driver, name, expected) => {
    expect(resolveModelShortName({ name }, driver)).toBe(expected);
  });

  it("preserves a supplied short name ahead of the derived label", () => {
    expect(resolveModelShortName({ name: "GPT-6.1-Sol", shortName: "Chosen label" }, "codex")).toBe("Chosen label");
  });

  it("falls back to the derived label when the supplied short name is empty", () => {
    expect(resolveModelShortName({ name: "GPT-6.1-Sol", shortName: "" }, "codex")).toBe("6.1 Sol");
  });

  it("strips a vendor prefix, ignores parenthesized words and keeps spaced names as written", () => {
    expect(resolveModelShortName({ name: "OpenAI: GPT-6.1-Sol" }, "codex")).toBe("6.1 Sol");
    expect(resolveModelShortName({ name: "Claude Opus-5 (beta)" }, "claudeAgent")).toBe("Opus-5 (beta)");
    expect(resolveModelShortName({ name: "Gemini 3.1 (Pro)" }, "antigravity")).toBeUndefined();
    expect(resolveModelShortName({ name: "Grok 4 Heavy" }, "cursor")).toBe("4 Heavy");
    expect(resolveModelShortName({ name: "Muse v2.1b" }, "muse")).toBeUndefined();
    expect(resolveModelShortName({ name: "lowercase: model" }, null)).toBeUndefined();
  });
});
