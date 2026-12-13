import { describe, expect, it } from "vite-plus/test";

import { getMobileThemeVariables } from "./mobileTheme";
import {
  buildComposerBotMentionIndex,
  resolveComposerBotChip,
  type ComposerBotMentionTarget,
} from "./composerBotMentions";

const DARK_THEME = getMobileThemeVariables("goat-chat", "dark");
const LIGHT_THEME = getMobileThemeVariables("goat-chat", "light");

const BOTS: ReadonlyArray<ComposerBotMentionTarget> = [
  {
    botId: "main",
    handle: "GOAT",
    name: "GOAT",
    role: "main",
    avatar: null,
    color: null,
  },
  {
    botId: "new-bot",
    handle: "New-bot",
    name: "New-bot",
    role: "member",
    avatar: "cloud",
    color: "ember",
  },
  {
    botId: "shuffle",
    handle: "셔플",
    name: "셔플",
    role: "member",
    avatar: "squircle",
    color: "#D6A23F",
  },
  {
    botId: "octo",
    handle: "Octo",
    name: "Octo",
    role: "member",
    avatar: "🐙",
    color: "glacier",
  },
  {
    botId: "photo",
    handle: "Photo-Bot",
    name: "Photo Bot",
    role: "member",
    avatar: "round",
    color: "dusk",
    avatarImageUri: "file:///cache/avatar.png",
    avatarCrop: "rounded",
  },
];

describe("composerBotMentions", () => {
  it("resolves main GOAT bot as vector goat head with monochrome ink and @GOAT label", () => {
    const index = buildComposerBotMentionIndex(BOTS);
    const chip = resolveComposerBotChip("goat", index, DARK_THEME);
    expect(chip).not.toBeNull();
    expect(chip?.label).toBe("@GOAT");
    expect(chip?.iconUri).toBeNull();
    expect(chip?.botAvatar.kind).toBe("vector");
    expect(chip?.botAvatar.viewBox).toEqual([2, 2, 20, 20]);
    expect(chip?.botAvatar.bodyEllipses).toHaveLength(1);
    expect(chip?.botAvatar.bodyPaths?.length).toBeGreaterThanOrEqual(4);
    // All bodyPaths must be arc-free (M/L/C/Z only) so Swift and Kotlin draw them without arc math.
    for (const path of chip?.botAvatar.bodyPaths ?? []) {
      expect(path).not.toMatch(/[aA]/);
    }
    expect(chip?.botAvatar.eyes).toHaveLength(2);
    expect(chip?.botAvatar.bodyFill).toBe(DARK_THEME["--color-icon"]);
    expect(chip?.botAvatar.eyesFill).toBe(DARK_THEME["--color-screen"]);
  });

  it("resolves Korean member bot @셔플 (including NFD input) to its yellow squircle vector face", () => {
    const index = buildComposerBotMentionIndex(BOTS);
    const nfd = "셔플".normalize("NFD");
    const chip = resolveComposerBotChip(nfd, index, LIGHT_THEME);
    expect(chip).not.toBeNull();
    expect(chip?.label).toBe("@셔플");
    expect(chip?.botAvatar.kind).toBe("vector");
    expect(chip?.botAvatar.viewBox).toEqual([0, 0, 40, 40]);
    expect(chip?.botAvatar.bodyPaths).toHaveLength(1);
    expect(chip?.botAvatar.bodyEllipses).toEqual([]);
    expect(chip?.botAvatar.bodyFill).toBe("#D6A23F");
    expect(chip?.botAvatar.eyes).toHaveLength(2);
    expect(chip?.botAvatar.eyesFill).toBe(LIGHT_THEME["--color-screen"]);
  });

  it("resolves named palette color on preset shape bot @New-bot (case-insensitive)", () => {
    const index = buildComposerBotMentionIndex(BOTS);
    const chip = resolveComposerBotChip("new-bot", index, DARK_THEME);
    expect(chip).not.toBeNull();
    expect(chip?.label).toBe("@New-bot");
    expect(chip?.botAvatar.kind).toBe("vector");
    expect(chip?.botAvatar.bodyFill).toBe("#E9782F");
  });

  it("resolves emoji member bot as glyph badge with colored circle", () => {
    const index = buildComposerBotMentionIndex(BOTS);
    const chip = resolveComposerBotChip("Octo", index, DARK_THEME);
    expect(chip).not.toBeNull();
    expect(chip?.label).toBe("@Octo");
    expect(chip?.botAvatar.kind).toBe("glyph");
    expect(chip?.botAvatar.glyph).toBe("🐙");
    expect(chip?.botAvatar.badgeFill).toBe("#3E9DA0");
  });

  it("resolves custom local avatarImageUri with crop framing and synchronous vector fallback", () => {
    const index = buildComposerBotMentionIndex(BOTS);
    const chip = resolveComposerBotChip("Photo-Bot", index, DARK_THEME);
    expect(chip).not.toBeNull();
    expect(chip?.label).toBe("@Photo-Bot");
    expect(chip?.iconUri).toBe("file:///cache/avatar.png");
    expect(chip?.botAvatar.kind).toBe("image");
    expect(chip?.botAvatar.crop).toBe("rounded");
    expect(chip?.botAvatar.bodyPaths).toHaveLength(1);
  });

  it("returns null for non-bot mentions like file paths or machines", () => {
    const index = buildComposerBotMentionIndex(BOTS);
    expect(resolveComposerBotChip("src/App.tsx", index, DARK_THEME)).toBeNull();
    expect(resolveComposerBotChip("Mac-Studio", index, DARK_THEME)).toBeNull();
  });
});
