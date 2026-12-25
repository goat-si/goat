// @vitest-environment jsdom
// The former Korean words 머신, 디바이스, 스레드 and 채팅 still find what now says 기기, 모바일 기기 and 새 대화.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { filterCommandPaletteGroups, type CommandPaletteActionItem } from "../components/CommandPalette.logic";
import { useCommandPaletteSettingsItems } from "../components/useCommandPaletteSettingsItems";
import { V1I18n } from "../i18n.tsx";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import { SETTINGS_SEARCH_ENTRIES, searchSettingsEntries } from "../settings/settingsSearch.ts";
import { EXTRA_SETTINGS_SEARCH_ENTRIES } from "../settings/settingsSearchExtra.ts";
import { withCurrentKoreanWords } from "./formerKoreanWords.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
beforeAll(() => loadWebLocale("ko"));
beforeEach(() => setWebLocaleForTest("ko"));
afterEach(() => setWebLocaleForTest(null));

const action = (value: string, title: string): CommandPaletteActionItem => ({ kind: "action", value, title, searchTerms: [], icon: null, run: async () => {} });

function palette(query: string): string[] {
  let settings: ReadonlyArray<CommandPaletteActionItem> = [];
  function Probe() {
    settings = useCommandPaletteSettingsItems(true);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(<V1I18n><Probe /></V1I18n>));
  act(() => root.unmount());
  const actions = [
    action("new-in", webT("palette.newThreadIn")),
    action("new-here", webT("search.newThreadInProject", { project: "api-server" })),
    action("other-machine", webT("newThread.addProject.anotherMachine")),
    action("fleet", webT("palette.openFleet")),
  ];
  return filterCommandPaletteGroups({ activeGroups: [{ value: "actions", label: "", items: actions }], query, isInSubmenu: false, projectSearchItems: [], threadSearchItems: [], settingsSearchLabel: "Settings", settingsSearchItems: settings })
    .flatMap((group) => group.items.map((item) => item.value));
}

const sidebar = (query: string): string[] =>
  searchSettingsEntries(query, { isMac: true, osPermissions: true, certTrust: true, openAtLogin: true, entries: [...SETTINGS_SEARCH_ENTRIES, ...EXTRA_SETTINGS_SEARCH_ENTRIES] }).map((entry) => entry.id);

describe("the command palette", () => {
  it.each(["새 스레드", "새스레드", "새 채팅", "스레드", "채팅", "새 대화"])("finds the new chat commands with %s", (query) => {
    expect(palette(query)).toEqual(expect.arrayContaining(["new-in", "new-here"]));
  });
  it.each(["머신", "기기"])("finds computers with %s", (query) => {
    expect(palette(query)).toEqual(expect.arrayContaining(["setting:machines", "setting:fleet"]));
  });
  it.each(["디바이스", "폰", "모바일 기기"])("finds the page for phones with %s", (query) => {
    expect(palette(query)).toContain("setting:devices");
  });
});

describe("the settings search", () => {
  it.each(["머신", "기기"])("finds computers with %s", (query) => {
    expect(sidebar(query)).toEqual(expect.arrayContaining(["page-fleet", "page-machines"]));
  });
  it.each(["디바이스", "폰", "모바일 기기", "디바이스 지원"])("finds phones with %s", (query) => {
    expect(sidebar(query)).toContain("device-support");
  });
  it.each(["새 스레드", "새 대화", "채팅", "스레드"])("finds the setting about new chats with %s", (query) => {
    expect(sidebar(query)).toContain("general-sidebar-project-grouping");
  });
});

it("leaves a query without a former word alone", () => {
  expect(withCurrentKoreanWords("기기")).toBeNull();
  expect(withCurrentKoreanWords("machine")).toBeNull();
  expect(withCurrentKoreanWords("머신 부하".normalize("NFD"))).toBe("기기 부하");
});
