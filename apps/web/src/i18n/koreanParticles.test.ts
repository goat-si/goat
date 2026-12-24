import { describe, expect, it } from "vitest";
import { subpageBackLabel } from "../settings/SettingsPageShell.tsx";
import { settleKoreanDirection } from "./koreanParticles.ts";
import { loadWebLocale, t, type WebTranslationKey, type WebTranslationVars } from "./index.ts";

describe("settleKoreanDirection", () => {
  it.each([
    ["메모리(으)로 돌아가기", "메모리로 돌아가기"],
    ["봇 및 채널(으)로 돌아가기", "봇 및 채널로 돌아가기"],
    ["설정(으)로 돌아가기", "설정으로 돌아가기"],
    ["프로젝트 및 Git(으)로 돌아가기", "프로젝트 및 Git으로 돌아가기"],
  ])("%s", (before, after) => expect(settleKoreanDirection(before)).toBe(after));

  it("keeps both forms where the reading is unknown", () => {
    expect(settleKoreanDirection("studio-2(으)로 전환")).toBe("studio-2(으)로 전환");
    expect(settleKoreanDirection("Back to Memory")).toBe("Back to Memory");
  });
});

it("every page with the settings back button reads well in Korean", async () => {
  await loadWebLocale("ko");
  const ko = (key: WebTranslationKey, vars?: WebTranslationVars) => t(key, vars, "ko");
  const pages = ["settings.memory.title", "settings.section.botsChannels", "settings.section.projectsGit"] as const;
  expect(pages.map((page) => subpageBackLabel(ko, ko(page)))).toEqual(["메모리로 돌아가기", "봇 및 채널로 돌아가기", "프로젝트 및 Git으로 돌아가기"]);
  expect(subpageBackLabel((key, vars) => t(key, vars, "en"), "Memory")).toBe("Back to Memory");
});
