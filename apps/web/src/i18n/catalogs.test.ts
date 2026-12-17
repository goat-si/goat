// @vitest-environment jsdom
import * as fs from "node:fs";
import * as path from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import enCatalog from "./translations/en.ts";
import koCatalog from "./translations/ko.ts";
import gtConfig from "../gt.config.json";
import {
  DEFAULT_WEB_LOCALE,
  getWebLocale,
  normalizeWebLocale,
  setWebLocaleForTest,
  SUPPORTED_WEB_LOCALES,
  t,
} from "./index.ts";
import { SETTINGS_GROUPS, SettingsNav } from "../settings/SettingsNav.tsx";
import { deriveStatusBanners, StatusBanners } from "../threads/StatusBanners.tsx";
import { SharedTitlebarControls } from "../shell/TopBar.tsx";
import { MACHINE_FORMS } from "./machine.ts";

const SRC_ROOT = path.resolve(__dirname, "..");

const FORBIDDEN_KO_TRANSLATIONESE = [
  "처리가 완료되었습니다",
  "원활한 경험을 제공합니다",
  "하실 수 있으십니다",
  "정상적으로 조회되었습니다",
  "혁신적인 솔루션",
  "진행하시겠습니까",
];

// A language's grammatical form of the machine word ({machineObj}, {thisMachine}, ...) stands for English's {machineNoun}.
function extractPlaceholders(value: string): string[] {
  const names = [...value.matchAll(/\{([A-Za-z0-9_]+)\}/g)].map((m) => m[1] ?? "");
  const others = names.filter((name) => !(MACHINE_FORMS as readonly string[]).includes(name));
  if (others.length < names.length) others.push("machineNoun");
  return others.sort();
}

function walkSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      // Skip the lifted v1 tree (GOAT 1's catalog translates it) and build/test fixtures.
      if (entry.name === "v1" || entry.name === "node_modules") continue;
      out.push(...walkSourceFiles(full));
    } else if (/\.tsx?$/.test(entry.name) && !/\.(test\.tsx?|d\.ts)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

function collectReferencedWebI18nKeys(): Array<{ readonly file: string; readonly key: string }> {
  const refs: Array<{ readonly file: string; readonly key: string }> = [];
  const callRe = /(?<![.\w])(?:webT|webTForLocale|tr)\(\s*"([^"]+)"/g;
  for (const file of walkSourceFiles(SRC_ROOT)) {
    const rel = path.relative(SRC_ROOT, file);
    if (rel.startsWith("i18n/")) continue;
    const text = fs.readFileSync(file, "utf8");
    for (const match of text.matchAll(callRe)) {
      const key = match[1];
      if (key) refs.push({ file: rel, key });
    }
    // Also capture SettingsNav's typed `labelKey: "..."` registry entries.
    for (const match of text.matchAll(/labelKey:\s*"([^"]+)"/g)) {
      const key = match[1];
      if (key) refs.push({ file: rel, key });
    }
  }
  return refs;
}

function mount(node: React.ReactElement) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  return {
    container,
    unmount: () => {
      act(() => {
        root.unmount();
      });
      container.remove();
    },
  };
}

afterEach(() => {
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

// Each language's merged catalog as the runtime loads it (translations/<locale>.ts over translations/<locale>/*.json).
const WEB_CATALOGS = import.meta.glob<{ readonly default: Record<string, string> }>("./translations/*.ts", { eager: true });

function readCatalog(locale: string): Record<string, string> {
  const catalog = WEB_CATALOGS["./translations/" + locale + ".ts"];
  if (!catalog) throw new Error("no catalog module for " + locale);
  return catalog.default;
}

describe("web i18n catalogs and copy quality", () => {
  it("keeps Korean archive and library labels distinct across both catalogs", () => {
    const lifted = JSON.parse(fs.readFileSync(path.join(__dirname, "lifted-translations/ko.json"), "utf8"));
    expect(lifted["2a546119bf3879ee"]).toBe(koCatalog["sidebar.childMenu.archive"]);
    expect(koCatalog["sidebar.childMenu.archive"]).toBe("보관");
    expect(koCatalog["sidebar.archived.heading"]).toBe("보관된 스레드");
    expect(koCatalog["botSidebar.tabLibrary"]).toBe("라이브러리");
  });

  it("names the current Settings destinations and the auto-pull guard in every locale", () => {
    const sections = SETTINGS_GROUPS.flatMap((group) => group.sections);
    for (const locale of SUPPORTED_WEB_LOCALES) {
      const catalog = readCatalog(locale);
      const vault = catalog["settings.section.vaultSecrets"];
      expect(sections.filter((s) => s.labelKey && catalog[s.labelKey] === vault).map((s) => s.path))
        .toEqual(["/settings/secrets"]);
      for (const [key, ...parts] of [
        ["diskWarning.body", "memoryStorage", "storage"],
        ["settings.projects.checkouts.truncated", "memoryStorage", "storage"],
        ["threadDelete.toast.deletedDescription", "memoryStorage", "archivedThreads"],
        ["shortcuts.help.footerHint", "general", "shortcuts"],
        ["composer.voice.unavailableTooltip", "general", "shortcuts", "voice"],
        ["deviceAuth.pairedCheckSettings", "phoneDevices"],
        ["deviceAuth.pairedAndroidAgentOn", "phoneDevices"],
        ["settings.devices.phoneSetup.access.skillOff", "skillsMcp"],
      ] as const) {
        const destination = parts.map((part) => catalog["settings.section." + part]).join(" › ");
        expect(catalog[key], locale + " " + key).toContain(destination);
      }
      expect(catalog["settings.projects.autoPullDescription"], locale).toContain("fast-forward");
    }
  });

  it("ships GOAT 1's 9 languages (v1 apps/web/gt.config.json:2-3 @916b5ccc), each with every English key", () => {
    expect(SUPPORTED_WEB_LOCALES).toEqual([gtConfig.defaultLocale, ...gtConfig.locales]);
    expect(SUPPORTED_WEB_LOCALES).toHaveLength(9);
    const en = enCatalog as Record<string, string>;
    for (const locale of gtConfig.locales) {
      const catalog = readCatalog(locale);
      expect(Object.keys(catalog).sort(), locale + " keys").toEqual(Object.keys(en).sort());
      for (const [key, source] of Object.entries(en)) {
        const value = catalog[key] ?? "";
        expect(value.trim().length, locale + "[" + key + "] must be non-empty").toBeGreaterThan(0);
        expect(extractPlaceholders(value), locale + " placeholder mismatch on " + key).toEqual(extractPlaceholders(source));
      }
    }
  });

  it("maintains 100% key parity between en.json and ko.json", () => {
    const enKeys = Object.keys(enCatalog).sort();
    const koKeys = Object.keys(koCatalog).sort();
    expect(enKeys.length).toBeGreaterThan(0);
    expect(koKeys).toEqual(enKeys);
  });

  it("ensures every translation value is non-empty and placeholder sets match identically", () => {
    const en = enCatalog as Record<string, string>;
    const ko = koCatalog as Record<string, string>;
    for (const key of Object.keys(en)) {
      const enVal = en[key] ?? "";
      const koVal = ko[key] ?? "";
      expect(enVal.trim().length, `en[${key}] must be non-empty`).toBeGreaterThan(0);
      expect(koVal.trim().length, `ko[${key}] must be non-empty`).toBeGreaterThan(0);
      expect(extractPlaceholders(koVal), `placeholder mismatch on ${key}`).toEqual(
        extractPlaceholders(enVal),
      );
    }
  });

  it("verifies every referenced web i18n key in apps/web/src exists in both en.json and ko.json", () => {
    const en = enCatalog as Record<string, string>;
    const ko = koCatalog as Record<string, string>;
    const refs = collectReferencedWebI18nKeys();
    expect(refs.length).toBeGreaterThan(0);

    const missing = refs.filter(({ key }) => !(key in en) || !(key in ko));
    expect(missing).toEqual([]);
  });

  it("enforces Korean copy quality guardrails (zero forbidden translationese tells)", () => {
    const violations: string[] = [];
    for (const [key, value] of Object.entries(koCatalog)) {
      for (const banned of FORBIDDEN_KO_TRANSLATIONESE) {
        if (value.includes(banned)) {
          violations.push(`${key}: contains forbidden phrase "${banned}"`);
        }
      }
    }
    expect(violations).toEqual([]);
  });

  it("enforces Memory v2 plain-language and zero em-dash guardrails in EN and KO catalogs", () => {
    const forbiddenJargon = /\b(?:journal|journals|vector|vectors|hlc|lww)\b/i;
    const jargonViolations: string[] = [];
    const emDashViolations: string[] = [];

    for (const [key, value] of Object.entries(enCatalog)) {
      if (!key.startsWith("settings.memory.")) continue;
      if (forbiddenJargon.test(value)) {
        jargonViolations.push(`en.${key}: "${value}"`);
      }
      if (value.includes("—")) {
        emDashViolations.push(`en.${key}: "${value}"`);
      }
    }
    for (const [key, value] of Object.entries(koCatalog)) {
      if (!key.startsWith("settings.memory.")) continue;
      if (forbiddenJargon.test(value)) {
        jargonViolations.push(`ko.${key}: "${value}"`);
      }
      if (value.includes("—")) {
        emDashViolations.push(`ko.${key}: "${value}"`);
      }
    }

    expect(jargonViolations).toEqual([]);
    expect(emDashViolations).toEqual([]);
  });

  it("defaults to English and normalizes Korean locale tags", () => {
    expect(DEFAULT_WEB_LOCALE).toBe("en");
    expect(getWebLocale()).toBe("en");
    expect(normalizeWebLocale("ko")).toBe("ko");
    expect(normalizeWebLocale("ko-KR")).toBe("ko");
    expect(normalizeWebLocale("KO_KR")).toBe("ko");
    expect(normalizeWebLocale("en-US")).toBe("en");
    expect(normalizeWebLocale("de")).toBe("de");
    expect(normalizeWebLocale("de-AT")).toBe("de");
    expect(normalizeWebLocale("pt-BR")).toBe("pt-BR");
    expect(normalizeWebLocale("pt_br")).toBe("pt-BR");
    expect(normalizeWebLocale("zh")).toBe("zh");
    expect(normalizeWebLocale("zh-CN")).toBe("zh");
    expect(normalizeWebLocale("zh-TW")).toBe("en");
    expect(normalizeWebLocale("fr-CA")).toBe("fr");
    expect(normalizeWebLocale("it")).toBe("en");
    expect(normalizeWebLocale("")).toBe("en");
    expect(normalizeWebLocale(undefined)).toBe("en");

    expect(t("settings.nav.searchPlaceholder")).toBe("Search settings");
    expect(t("settings.nav.searchPlaceholder", undefined, "ko")).toBe("설정 검색");
    expect(t("settings.topbar.breadcrumb", { section: "메모리" }, "ko")).toBe("설정 › 메모리");
  });
});

describe("web i18n live rendering in English and Korean", () => {
  it("renders SettingsNav labels, placeholder, and empty state in Korean and reacts to document.documentElement.lang", async () => {
    const onOpen = vi.fn();
    const view = mount(createElement(SettingsNav, { path: "/settings/general", onOpen }));

    const input = view.container.querySelector("input");
    expect(input?.getAttribute("placeholder")).toBe("Search settings");
    expect(view.container.textContent).toContain("Appearance");
    expect(view.container.textContent).toContain("Memory & Storage");

    await act(async () => {
      document.documentElement.lang = "ko-KR";
      await Promise.resolve();
    });

    expect(input?.getAttribute("placeholder")).toBe("설정 검색");
    expect(view.container.textContent).toContain("모양");
    expect(view.container.textContent).toContain("메모리 및 저장소");
    expect(view.container.textContent).toContain("프로바이더");
    expect(view.container.textContent).toContain("스킬 및 MCP");

    view.unmount();
  });

  it("renders TopBar bell aria-label and StatusBanners in Korean vs English", () => {
    setWebLocaleForTest("en");
    const enBanners = deriveStatusBanners({
      connection: "closed",
      everConnected: true,
      disconnectCount: 1,
      fenced: true,
      providerUsage: {
        state: "value",
        kind: "session",
        stale: false,
        exhausted: true,
        low: true,
        remainingPercent: 0,
        label: "5-hour window",
        checkedAt: "2026-11-30T00:00:00Z",
        resetsAt: null,
      },
    });
    expect(enBanners.map((b) => b.label)).toEqual([
      "Host disconnected",
      "Thread stopped",
      "Usage limit reached",
    ]);

    setWebLocaleForTest("ko");
    const koBanners = deriveStatusBanners({
      connection: "closed",
      everConnected: true,
      disconnectCount: 1,
      fenced: true,
      providerUsage: {
        state: "value",
        kind: "session",
        stale: false,
        exhausted: true,
        low: true,
        remainingPercent: 0,
        label: "5시간 한도",
        checkedAt: "2026-11-30T00:00:00Z",
        resetsAt: null,
      },
    });
    expect(koBanners.map((b) => b.label)).toEqual([
      "호스트 연결 끊김",
      "스레드 중단됨",
      "사용량 한도 도달",
    ]);

    const bannersView = mount(
      createElement(StatusBanners, { items: koBanners, onRetry: vi.fn(), onSwitchModel: vi.fn() }),
    );
    expect(bannersView.container.textContent).toContain("다시 시도");
    expect(bannersView.container.textContent).toContain("모델 전환");
    bannersView.unmount();

    const topBarView = mount(
      createElement(SharedTitlebarControls, {
        sidebarOpen: true,
        onToggleSidebar: vi.fn(),
        onOpenGoat: vi.fn(),
      }),
    );
    expect(topBarView.container.querySelector("[data-thread-sidebar-bell]")).toBeNull();
    const toggleBtn = topBarView.container.querySelector('[data-sidebar="trigger"]');
    expect(toggleBtn?.getAttribute("aria-label")).toBe("메인 사이드바 전환");
    const brandLink = topBarView.container.querySelector("[data-goat-brand]");
    expect(brandLink?.getAttribute("aria-label")).toBe("GOAT 봇 열기");
    topBarView.unmount();

    expect(t("nav.turnOffActivityViewPriority", { count: 2 }, "ko")).toBe("활동 보기 끄기, 우선 항목 2개");
    expect(t("nav.viewActivity", undefined, "ko")).toBe("활동 보기");
  });

  it("translates MCP-5 dock, card, and panel keys cleanly in both English and Korean", () => {
    expect(t("dock.secret.header", undefined, "en")).toBe("Secret");
    expect(t("dock.secret.header", undefined, "ko")).toBe("보안 정보");
    expect(t("dock.handoff.header", undefined, "en")).toBe("Handoff");
    expect(t("dock.handoff.header", undefined, "ko")).toBe("직접 처리");
    expect(t("handoff.action.takeOver", undefined, "en")).toBe("Take over");
    expect(t("handoff.action.takeOver", undefined, "ko")).toBe("직접 제어");
    expect(t("automations.title", undefined, "en")).toBe("Automations");
    expect(t("automations.title", undefined, "ko")).toBe("자동화");
    expect(t("mcpApp.fullscreen", undefined, "en")).toBe("Full screen");
    expect(t("mcpApp.fullscreen", undefined, "ko")).toBe("전체 화면");
  });
});
