// @vitest-environment jsdom
// Settings › General sections, search and machine scope read the GOAT 2 catalog, so Korean shows Korean.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { V1I18n } from "../../surfaces.ts";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import { PrivacyMaskIndicator } from "../../privacy/PrivacyMaskIndicator.tsx";
import { setPrivacyMaskEnabled } from "../../privacy/privacyMaskStore.ts";
import { resolveSettingsMachineScope, type SettingsScopeMachine } from "../settingsScope.tsx";
import { searchGeneralPageAndOtherSettings } from "../settingsSearch.ts";
import { GeneralBrowserSection } from "./GeneralBrowserSection.tsx";
import { GeneralDiffSection } from "./GeneralDiffSection.tsx";
import { GeneralDisplayReadingSection } from "./GeneralDisplayReadingSection.tsx";
import { GeneralScreenSharingSection } from "./GeneralScreenSharingSection.tsx";
import { GeneralSidebarSection } from "./GeneralSidebarSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  setPrivacyMaskEnabled(false);
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

it("renders the General sections in Korean from the catalog", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <V1I18n>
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

it("keeps the privacy mask in its own section and says so when the browser cannot hide text", async () => {
  setPrivacyMaskEnabled(true); // Saved as on, for example by a newer browser with the same profile.
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <V1I18n>
        <GeneralScreenSharingSection />
        <GeneralDisplayReadingSection />
        <PrivacyMaskIndicator onOpenSetting={() => {}} />
      </V1I18n>,
    );
  });

  const row = container.querySelector("#privacy-mask");
  expect(row?.closest("#screen-sharing")).not.toBeNull();
  expect(container.querySelector("#reading-and-accessibility #privacy-mask")).toBeNull();
  expect(container.querySelector("#screen-sharing")?.textContent).toContain("화면 공유");
  // jsdom has no CSS.highlights, like an old browser: no switch that claims to work, no example that stays readable.
  expect(row?.textContent).toContain("이 브라우저에서는 화면의 텍스트를 가릴 수 없어요.");
  expect(row?.querySelector("[data-privacy-mask-example]")).toBeNull();
  const toggle = row?.querySelector('[role="switch"]');
  expect(toggle?.getAttribute("aria-checked")).toBe("false");
  expect(toggle?.hasAttribute("data-disabled")).toBe(true);
  expect(row?.querySelectorAll("button")).toHaveLength(toggle?.tagName === "BUTTON" ? 1 : 0); // No reset arrow.
  expect(container.querySelector("[data-privacy-mask-indicator]")).toBeNull();

  await act(async () => root.unmount());
});

it("finds the privacy mask by screen sharing in Korean and English", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const korean = searchGeneralPageAndOtherSettings("화면 공유", { isMac: false }).onThisPage[0];
  expect(korean?.targetId).toBe("privacy-mask");
  expect(korean?.section).toBe("화면 공유");

  setWebLocaleForTest("en");
  const english = searchGeneralPageAndOtherSettings("screen share", { isMac: false }).onThisPage[0];
  expect(english?.targetId).toBe("privacy-mask");
  expect(english?.section).toBe("Screen sharing");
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
