import { describe, expect, it } from "vitest";
import { parseStandaloneComposerSlashCommand } from "../v1/seam/composer-logic.ts";
import { interactionModeAvailable, PLAN_MODE_ENABLED } from "./planMode.ts";

describe("standalone interaction mode commands", () => {
  it("recognizes only the complete command, ignoring case and surrounding whitespace", () => {
    expect(parseStandaloneComposerSlashCommand(" /PLAN  ")).toBe("plan");
    expect(parseStandaloneComposerSlashCommand("/default")).toBe("default");
    expect(parseStandaloneComposerSlashCommand("/plan details")).toBeNull();
  });
});

describe("interaction mode availability", () => {
  it("is off for every target while Plan mode is disabled (owner 2026-12-05)", () => {
    expect(PLAN_MODE_ENABLED).toBe(false);
    expect(interactionModeAvailable({ supported: true, remote: false, bot: false })).toBe(false);
  });

  it.skipIf(!PLAN_MODE_ENABLED)("requires the switch, a supported provider and a local non-bot target", () => {
    const eligible = { supported: true, remote: false, bot: false };
    expect(interactionModeAvailable(eligible)).toBe(true);
    expect(interactionModeAvailable({ ...eligible, supported: false })).toBe(false);
    expect(interactionModeAvailable({ ...eligible, remote: true })).toBe(false);
    expect(interactionModeAvailable({ ...eligible, bot: true })).toBe(false);
  });
});
