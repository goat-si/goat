import { useLocation, useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { useGT, useMessages } from "gt-react";
import { createElement } from "react";

import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "./CommandPalette.logic";
import { SettingsIcon } from "./solar";
import { settingsForThisPlatform, SETTINGS_SECTION_LABELS } from "./settings/settingsSearch";
import { useAvailableSettingsSearchItems } from "./settings/useAvailableSettingsSearchItems";
import "../i18n/groups/settings.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";

const NO_SETTINGS_ITEMS: ReadonlyArray<CommandPaletteActionItem> = [];
// The registry's extra search words are English. In another language a page is also found by the word for "Settings" and
// by the words of its description. Search takes a short query as a whole word only, and most Korean words are short.
const PAGE_DESCRIPTION_KEYS: Readonly<Record<string, WebTranslationKey | null>> = {
  general: null,
  "source-control": "settings.search.pageSourceControl.description",
  appearance: "settings.search.pageAppearance.description",
  "computer-use": "settings.search.pageComputerUse.description",
  permissions: "settings.search.pagePermissions.description",
  "goat-bot": "settings.search.pageGoatBot.description",
  projects: "settings.search.pageProjects.description",
  storage: "settings.search.pageStorage.description",
  integrations: "settings.search.pageIntegrations.description",
  notifications: "settings.search.pageNotifications.description",
  keybindings: "settings.search.pageKeybindings.description",
  fleet: "settings.search.pageFleet.description",
  machines: "settings.search.pageMachines.description",
  devices: "settings.search.pageDevices.description",
  memory: "settings.search.memoryPage.description",
  archived: "settings.search.pageArchived.description",
  "snap-shot": "settings.search.snapShotPage.description",
  developer: "settings.search.pageDeveloper.description",
  providers: "settings.search.pageProviders.description",
};
const settingsPaletteIcon = createElement(SettingsIcon, { className: ITEM_ICON_CLASS });

/**
 * Every setting as a palette row, so settings get the palette's word starts and typo
 * tolerance. Its own hook so the compiler keeps the rows across keystrokes. Only a search
 * lists settings, so opening the palette does not translate them.
 */
export function useCommandPaletteSettingsItems(
  searching: boolean,
): ReadonlyArray<CommandPaletteActionItem> {
  const gt = useGT();
  const m = useMessages();
  const t = useWebT();
  const locale = useWebLocale();
  const navigate = useNavigate();
  const pathname = useLocation({ select: (location) => location.pathname });
  const availableSettingsSearchItems = useAvailableSettingsSearchItems();
  if (!searching) return NO_SETTINGS_ITEMS;
  const translatedPageTerms = (id: string): readonly string[] => {
    const description = locale === "en" ? undefined : PAGE_DESCRIPTION_KEYS[id];
    if (description === undefined) return [];
    return description === null ? [t("nav.settings")] : [t("nav.settings"), t(description)];
  };
  return settingsForThisPlatform(availableSettingsSearchItems).map((item) => {
    const sourceSection = SETTINGS_SECTION_LABELS[item.to];
    const title = m(item.title);
    const section = m(sourceSection);
    const names = title === item.title ? [title] : [title, item.title];
    const keywords = [section, sourceSection, ...(item.searchTerms ?? []), ...translatedPageTerms(item.id)].filter(
      (term) => term.length > 0 && !names.includes(term),
    );
    return {
      kind: "action",
      value: `setting:${item.id}`,
      searchTerms: [...names, ...new Set(keywords)],
      ...(names.length > 1 ? { searchNameCount: names.length } : {}),
      title,
      description: gt("Settings · {section}", { section }),
      ...(item.secondary ? { secondary: true } : {}),
      icon: settingsPaletteIcon,
      run: async () => {
        await navigate({
          to: item.to,
          hash: item.targetId ?? item.id,
          replace: pathname === item.to,
          hashScrollIntoView: false,
        });
      },
    };
  });
}
