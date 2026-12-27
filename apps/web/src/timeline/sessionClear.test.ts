import { describe, expect, it } from "vitest";
import { isStandaloneClearCommand } from "@goat2/client/composer-trigger";
import { buildSlashMenuItems } from "../composer/composerSkillSlashSources.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import type { LogLine } from "../host/wire.ts";

describe("Web /clear slash command and timeline divider projection", () => {
  it("detects standalone /clear command without swallowing follow-up text", () => {
    expect(isStandaloneClearCommand("/clear")).toBe(true);
    expect(isStandaloneClearCommand("  /CLEAR  ")).toBe(true);
    expect(isStandaloneClearCommand("/clear now")).toBe(false);
    expect(isStandaloneClearCommand("please /clear")).toBe(false);
  });

  it("includes built-in /clear in slash catalog and dedupes provider /clear", () => {
    const items = buildSlashMenuItems({
      query: "cle",
      isAtPromptStart: true,
      canClear: true,
      canFork: false,
      sideChatAvailable: false,
      interactionModeEnabled: false,
      showSkillsInSlashMenu: false,
      globalSkills: [],
      disabledGlobalSkills: [],
      disabledBuiltInSkills: [],
      providerDriver: "claude",
      providerSlashCommands: [{ name: "clear", description: "Provider clear" }],
    });
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ id: "slash:clear", command: "clear", label: "/clear" });
  });

  it("projects session.cleared lines as deterministic session_cleared system_notice items", () => {
    const lines: LogLine[] = [
      { v: 4, seq: 3, at: "2026-12-11T00:00:00Z", type: "session.cleared", reason: "user_clear" },
      { v: 4, seq: 6, at: "2026-12-11T00:01:00Z", type: "session.cleared", reason: "bot_session_reset" },
    ];
    const projected = projectGoat2Thread({
      threadId: "t-1",
      lines,
      streaming: {},
      streamKinds: {},
      running: {},
    });
    const notices = projected.visibleTurnItems.filter((item) => item.item.type === "system_notice");
    expect(notices.map((n) => n.item.id)).toEqual([
      "session_cleared:user_clear:3",
      "session_cleared:bot_session_reset:6",
    ]);
  });
});
