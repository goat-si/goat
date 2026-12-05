// @vitest-environment jsdom
// Settings › General sections, quick-jump chips, search and machine scope read the GOAT 2 catalog, so Korean shows Korean.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { V1I18n } from "@v1/surfaces";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import { resolveSettingsMachineScope, type SettingsScopeMachine } from "../settingsScope.tsx";
import { searchGeneralPageAndOtherSettings } from "../settingsSearch.ts";
import { GeneralBrowserSection } from "./GeneralBrowserSection.tsx";
import { GeneralDiffSection } from "./GeneralDiffSection.tsx";
import { GeneralDisplayReadingSection } from "./GeneralDisplayReadingSection.tsx";
import { GeneralSettingsSearchBar } from "./GeneralSettingsSearchBar.tsx";
import { GeneralSidebarSection } from "./GeneralSidebarSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

it("renders the General sections and quick-jump chips in Korean from the catalog", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <V1I18n>
        <GeneralSettingsSearchBar />
        <GeneralDisplayReadingSection />
        <GeneralDiffSection />
        <GeneralSidebarSection />
        <GeneralBrowserSection />
      </V1I18n>,
    );
  });

  const text = container.textContent ?? "";
  expect(text).toContain("읽기 및 접근성");
  expect(text).toContain("수식 렌더링");
  expect(text).toContain("변경 사항 레이아웃");
  expect(text).toContain("사이드바 및 탐색");
  expect(text).toContain("링크 및 브라우저");
  expect(text).not.toContain("Reading & accessibility");
  const chips = Array.from(container.querySelectorAll("[data-general-section-jumps] button")).map(
    (button) => button.textContent,
  );
  expect(chips).toContain("링크 및 브라우저");
  expect(chips).toContain("관련 설정");
  expect(container.querySelector('[role="switch"][aria-label="수식 렌더링"]')).not.toBeNull();

  await act(async () => root.unmount());
});

it("finds settings by their Korean title and still by English words when the language is Korean", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const byKorean = searchGeneralPageAndOtherSettings("수식 렌더링", { isMac: false });
  expect(byKorean.onThisPage[0]?.id).toBe("general-math-rendering");
  expect(byKorean.onThisPage[0]?.title).toBe("수식 렌더링");
  expect(byKorean.onThisPage[0]?.section).toBe("읽기 및 접근성");

  const byEnglish = searchGeneralPageAndOtherSettings("diff layout", { isMac: false });
  expect(byEnglish.onThisPage[0]?.id).toBe("general-diff-layout");
  expect(byEnglish.onThisPage[0]?.title).toBe("변경 사항 레이아웃");

  setWebLocaleForTest("en");
  expect(searchGeneralPageAndOtherSettings("diff layout", { isMac: false }).onThisPage[0]?.title).toBe("Diff layout");
});

it("labels the machine scope in the requested language", async () => {
  await loadWebLocale("ko");
  const machines: SettingsScopeMachine[] = [
    { nodeId: "a", name: "Mac A", ref: { nodeId: "a", name: "Mac A" }, isLocal: true, online: true, state: "online" },
    { nodeId: "b", name: "Mac B", ref: { nodeId: "b", name: "Mac B" }, isLocal: false, online: true, state: "online" },
  ];
  const input = {
    pathname: "/settings/general",
    selectedMachineId: null,
    machines,
    fleetLoaded: true,
    remoteSettingsSupported: true,
  } as const;
  expect(resolveSettingsMachineScope({ ...input, locale: "ko" }).scope.label).toBe("모든 환경");
  expect(resolveSettingsMachineScope({ ...input, locale: "en" }).scope.label).toBe("All environments");
  const gone = resolveSettingsMachineScope({ ...input, selectedMachineId: "zzz", locale: "ko" }).scope;
  expect(gone.kind === "unavailable" ? gone.message : null).toBe("이 환경은 더 이상 쓸 수 없어요.");
});
