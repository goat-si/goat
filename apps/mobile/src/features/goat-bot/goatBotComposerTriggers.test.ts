import { EnvironmentId, ThreadId, type ServerProviderSkill } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  applyGoatBotSuggestion,
  detectGoatBotTrigger,
  GOAT_BOT_SUGGESTION_LIMIT,
  goatBotCaretAfterEdit,
  goatBotSuggestions,
  type GoatBotTriggerSources,
} from "./goatBotComposerTriggers";

const skill = (name: string, extra: Partial<ServerProviderSkill> = {}): ServerProviderSkill =>
  ({ name, path: `/s/${name}`, enabled: true, ...extra }) as ServerProviderSkill;
const env = EnvironmentId.make("goat2-mbp");
const sources = (overrides: Partial<GoatBotTriggerSources> = {}): GoatBotTriggerSources => ({
  skills: [],
  threads: [],
  machines: [],
  providerCommands: [],
  ...overrides,
});
const labels = (text: string, input: GoatBotTriggerSources, canOpenModel = true) =>
  goatBotSuggestions(detectGoatBotTrigger(text, text.length), input, { canOpenModel }).map(
    (item) => item.label,
  );

describe("goatBotSuggestions", () => {
  it("leaves coding-only commands out and offers provider commands only at the start", () => {
    const input = sources({
      providerCommands: [
        "plan",
        "default",
        "fork",
        "side",
        "status",
        "compact",
        "usage-limits",
        "review",
      ].map((name) => ({ name })),
    });
    expect(labels("/", input)).toEqual(["/model", "/review"]);
    expect(labels("/", input, false)).toEqual(["/review"]);
    // Mid-message a provider would not expand its command; GOAT's own /model still applies.
    expect(labels("please /", input)).toEqual(["/model"]);
    expect(labels("please /rev", input)).toEqual([]);
  });

  it("matches commands by name only, so an unknown command never matches a description", () => {
    const input = sources({
      providerCommands: [{ name: "review", description: "Review the current changes" }],
    });
    expect(labels("/rev", input)).toEqual(["/review"]);
    expect(labels("/changes", input)).toEqual([]);
  });

  it("drops agent-only and disabled skills, dedupes by name and caps the list", () => {
    const input = sources({
      skills: [
        skill("loop"),
        skill("loop"),
        skill("agent-only", { userInvocable: false }),
        skill("off", { enabled: false }),
        ...["a1", "a2", "a3", "a4", "a5", "a6"].map((name) => skill(name)),
      ],
    });
    const all = labels("$", input);
    expect(all).toHaveLength(GOAT_BOT_SUGGESTION_LIMIT);
    expect(all[0]).toBe("$loop");
    expect(all).not.toContain("$agent-only");
    expect(all).not.toContain("$off");
  });

  it("ranks a machine before a thread with the same match, and recent threads first", () => {
    const input = sources({
      machines: [{ environmentId: EnvironmentId.make("studio"), label: "studio" }],
      threads: [
        { environmentId: env, threadId: ThreadId.make("t-old"), title: "studio notes", updatedAt: "2026-01-01T00:00:00Z", machine: null },
        { environmentId: env, threadId: ThreadId.make("t-new"), title: "studio plan", updatedAt: "2026-12-01T00:00:00Z", machine: null },
      ],
    });
    expect(labels("@studio", input)).toEqual(["studio", "studio plan", "studio notes"]);
    expect(labels("@", input)).toEqual(["studio", "studio plan", "studio notes"]);
  });

  it("opens nothing for pull requests, prices or text without a trigger", () => {
    const input = sources({ skills: [skill("loop")] });
    expect(detectGoatBotTrigger("see #12", 7)).toBeNull();
    expect(labels("costs $5", input)).toEqual([]);
    expect(labels("hello", input)).toEqual([]);
  });
});

describe("applyGoatBotSuggestion", () => {
  it("replaces only the trigger and keeps the rest of the message", () => {
    const text = "use $lo please";
    const trigger = detectGoatBotTrigger(text, 7)!;
    const [loop] = goatBotSuggestions(trigger, sources({ skills: [skill("loop")] }), {
      canOpenModel: false,
    });
    expect(applyGoatBotSuggestion(text, trigger, loop!)).toEqual({
      text: "use $loop please",
      cursor: 10,
    });
  });
});

describe("goatBotCaretAfterEdit", () => {
  it("puts the caret after the typed or removed span", () => {
    expect(goatBotCaretAfterEdit("", "$")).toBe(1);
    expect(goatBotCaretAfterEdit("ab", "a$b")).toBe(2);
    expect(goatBotCaretAfterEdit("a$b", "ab")).toBe(1);
    expect(goatBotCaretAfterEdit("same", "same")).toBe(4);
  });
});
