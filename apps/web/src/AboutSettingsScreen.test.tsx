// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { AboutSettingsScreen, buildDescription, type AboutUpdateStatusView } from "./AboutSettingsScreen.tsx";
import { V1I18n } from "./i18n.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement | null = null;
let root: Root | null = null;

function mountScreen(updateStatus?: AboutUpdateStatusView): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root?.render(
      createElement(
        V1I18n,
        null,
        createElement<{ updateStatus?: AboutUpdateStatusView }>(AboutSettingsScreen, updateStatus ? { updateStatus } : {}),
      ),
    );
  });
  return container;
}

beforeEach(() => {
  setWebLocaleForTest("en");
});

afterEach(() => {
  if (root) {
    act(() => {
      root?.unmount();
    });
    root = null;
  }
  if (container) {
    container.remove();
    container = null;
  }
  setWebLocaleForTest(null);
});

describe("AboutSettingsScreen", () => {
  it("shows version, progress, release notes and the ready actions", () => {
    const later = vi.fn();
    const el = mountScreen({ description: "Update ready", actionLabel: "Restart to update", busy: false, onAction: vi.fn(), onLater: later, versionDelta: "1.0.0 → 1.1.0", downloadPercent: 45, releaseNotes: [{ version: "1.1.0", items: ["Fix"], totalItems: 1 }] });
    expect(el.textContent).toContain("1.0.0 → 1.1.0");
    expect(el.querySelector('[role="progressbar"]')?.getAttribute("aria-valuenow")).toBe("45");
    expect(el.textContent).toContain("45%");
    expect(el.querySelector('[role="region"]')?.textContent).toContain("Fix");
    const button = [...el.querySelectorAll("button")].find((item) => item.textContent === "Later");
    expect(button).toBeDefined();
    act(() => button?.click());
    expect(later).toHaveBeenCalledOnce();
  });

  it("formats buildDescription in EN and KO without Dev build metacopy", () => {
    expect(buildDescription(null, "en")).toBe("Build details are unavailable outside the desktop app.");
    expect(buildDescription(null, "ko")).toBe("데스크톱 앱 외부에서는 빌드 정보를 확인할 수 없어요.");
    expect(
      buildDescription({ commit: "abc123", branch: "main", builtAt: null, dirty: false }, "en"),
    ).toBe("Branch main, running from source.");
    expect(
      buildDescription({ commit: "abc123", branch: "main", builtAt: null, dirty: false }, "ko"),
    ).toBe("main 브랜치, 소스에서 실행 중.");
  });

  it("renders localized About copy without Dev build metacopy when updates are disabled", () => {
    const el = mountScreen();
    expect(el.textContent).toContain("About");
    expect(el.textContent).toContain("Updates");
    expect(el.textContent).toContain("Automatic updates are not available in this build.");
    expect(el.textContent).not.toContain("Dev build");
    expect(el.querySelector("#app-update-install-policy")).toBeNull();

    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(el.textContent).toContain("정보");
    expect(el.textContent).toContain("업데이트");
    expect(el.textContent).toContain("이 빌드에서는 자동 업데이트를 사용할 수 없어요.");
    expect(el.textContent).toContain("오픈 소스 라이선스");
  });

  it("renders the 3-way install policy control and fires onInstallPolicyChange in EN and KO", () => {
    const onInstallPolicyChange = vi.fn();
    const el = mountScreen({
      description: "Automatic updates are enabled (latest channel).",
      actionLabel: "Check for updates",
      busy: false,
      onAction: vi.fn(),
      installPolicy: "restart-when-idle",
      onInstallPolicyChange,
    });

    const row = el.querySelector("#app-update-install-policy");
    expect(row).not.toBeNull();
    expect(row?.textContent).toContain("Install updates");
    expect(row?.textContent).toContain("Restart when idle");
    expect(row?.textContent).toContain("Install on quit");
    expect(row?.textContent).toContain("Paused");

    const idleBtn = el.querySelector<HTMLButtonElement>('[data-install-policy="restart-when-idle"]');
    const quitBtn = el.querySelector<HTMLButtonElement>('[data-install-policy="install-on-quit"]');
    const pausedBtn = el.querySelector<HTMLButtonElement>('[data-install-policy="paused"]');
    expect(idleBtn?.getAttribute("aria-checked")).toBe("true");
    expect(quitBtn?.getAttribute("aria-checked")).toBe("false");
    expect(pausedBtn?.getAttribute("aria-checked")).toBe("false");
    expect(idleBtn?.tabIndex).toBe(0);
    expect(quitBtn?.tabIndex).toBe(-1);
    expect(pausedBtn?.tabIndex).toBe(-1);

    act(() => {
      idleBtn?.focus();
      idleBtn?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(quitBtn);
    act(() => {
      quitBtn?.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(pausedBtn);

    act(() => {
      quitBtn?.click();
      pausedBtn?.click();
    });
    expect(onInstallPolicyChange.mock.calls).toEqual([
      ["install-on-quit"],
      ["paused"],
      ["install-on-quit"],
      ["paused"],
    ]);

    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(row?.textContent).toContain("업데이트 설치 방식");
    expect(row?.textContent).toContain("유휴 시 재시작");
    expect(row?.textContent).toContain("종료 시 설치");
    expect(row?.textContent).toContain("일시 중지");
  });
});

describe("AboutSettingsScreen release notes (P1-04.3 item 2, GOAT 1 #3991)", () => {
  // GOAT 1 showed an offered update's notes in the sidebar update pill (SidebarUpdateReleaseNotes.tsx @ 916b5ccc1b2);
  // GOAT 2 has no pill, so the About page's Updates row is the only place an offered update appears.
  const offered: AboutUpdateStatusView = {
    description: "Update v1.3.0 is available.",
    actionLabel: "Download update",
    busy: false,
    onAction: () => {},
    releaseNotes: [
      { version: "1.3.0", items: ["Faster startup", "Fix the stop button"], totalItems: 5, intro: "A quicker launch." },
      { version: "1.2.9", items: ["Fix a crash"], totalItems: 1 },
    ],
    omittedReleaseCount: 2,
  };

  it("shows what changed in an offered update, newest first, in EN and KO", () => {
    const el = mountScreen(offered);
    const notes = el.querySelector('[aria-label="Update release notes"]');
    expect(notes).not.toBeNull();
    expect(notes?.textContent).toContain("What's changed");
    expect(notes?.textContent).toContain("A quicker launch.");
    expect([...(notes?.querySelectorAll("li") ?? [])].map((li) => li.textContent)).toEqual([
      "Faster startup",
      "Fix the stop button",
      "Fix a crash",
    ]);
    expect(notes?.textContent).toContain("Changes in 1.2.9");
    expect(notes?.textContent).toContain("3 more changes");
    expect(notes?.textContent).toContain("2 earlier releases");

    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(notes?.textContent).toContain("변경 사항");
  });

  it("shows no release notes when the update state has none", () => {
    const el = mountScreen({ ...offered, releaseNotes: [], omittedReleaseCount: 0 });
    expect(el.querySelector('[aria-label="Update release notes"]')).toBeNull();
  });
});

describe("AboutSettingsScreen manual download (P1-04.3 item 4, GOAT 1 #3993)", () => {
  it("links the release page after a failed install", () => {
    const el = mountScreen({
      description: "Could not install update v1.3.0. The installer was denied access.",
      actionLabel: "Retry install",
      busy: false,
      onAction: () => {},
      manualDownload: { version: "1.3.0", url: "https://github.com/goat-si/goat2-releases/releases/tag/goat2-v1.3.0" },
    });
    const link = el.querySelector<HTMLAnchorElement>('a[href="https://github.com/goat-si/goat2-releases/releases/tag/goat2-v1.3.0"]');
    expect(link?.textContent).toBe("Download v1.3.0 from GitHub");
    expect(link?.target).toBe("_blank");
  });
});
