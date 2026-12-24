import { BUILT_IN_THEMES } from "~/lib/themePalettes.ts";
import { MonitorIcon, PaletteIcon } from "~/components/solar";

import { useCustomThemes } from "../palette/useCustomThemes";
import { useEnvironmentThemeDefinitions } from "../palette/useEnvironmentTheme";
import { updateClientSettings, useClientSettings } from "../hooks/useSettings";
import {
  COLOR_PALETTES_SUPPORTED,
  LIQUID_GLASS_SUPPORTED,
  useTheme,
} from "../hooks/useTheme";
import { getThemeDefinition } from "../themePalette";
import {
  ADDON_ICON_CLASS,
  ITEM_ICON_CLASS,
  type CommandPaletteActionItem,
  type CommandPaletteSubmenuItem,
} from "./CommandPalette.logic";
import { toggleThemeEditorForTheme } from "./settings/themeEditorStore";
import {
  STANDARD_THEME_CARDS,
  getThemeCardDefinition,
  ThemePreviewCircle,
} from "./settings/ThemePreviewCircles";

import { APPEARANCE_OPTIONS, notifyThemeSaveFailure } from "../commandPaletteAppearance";
import "../i18n/groups/palette.ts";
import { useWebT } from "../i18n/index.ts";

export { APPEARANCE_OPTIONS, notifyThemeSaveFailure };

// Reads its own source hooks so the compiler caches the cards on them. Taking the
// sources as arguments would leave it hook-free, and the compiler would cache nothing.
function useThemeCards() {
  const customThemes = useCustomThemes();
  const environmentThemes = useEnvironmentThemeDefinitions();
  const seen = new Set<string>();
  return [
    ...STANDARD_THEME_CARDS.map((card) => ({ ...card, id: null })),
    ...[...BUILT_IN_THEMES, ...customThemes, ...environmentThemes]
      .filter((definition) => {
        if (seen.has(definition.id)) return false;
        seen.add(definition.id);
        return true;
      })
      .map(getThemeCardDefinition),
  ];
}

export function useCommandPaletteThemeItems() {
  const t = useWebT();
  const {
    theme,
    themeHalves,
    resolvedTheme,
    appearanceMode,
    setAppearanceMode,
    setTheme,
    setThemeHalf,
  } = useTheme();
  const themeCards = useThemeCards();
  const appearancePreset = useClientSettings((settings) => settings.appearancePreset);

  const changeThemeItem: CommandPaletteSubmenuItem | null = COLOR_PALETTES_SUPPORTED
    ? {
        kind: "submenu",
        value: "action:change-theme",
        searchTerms: ["change theme", "appearance", "colors", "palette"],
        title: t("palette.changeTheme"),
        icon: <PaletteIcon className={ITEM_ICON_CLASS} />,
        addonIcon: <PaletteIcon className={ADDON_ICON_CLASS} />,
        shortcutCommand: "theme.select",
        groups: [
          {
            value: "themes",
            label: t("palette.changeTheme"),
            items: themeCards.map(({ id, label, previews }) => ({
              kind: "action",
              value: id === null ? "theme:standard" : `theme:palette:${id}`,
              title: label,
              description: previews.length === 1 ? t(previews[0]!.mode === "light" ? "palette.themeForLight" : "palette.themeForDark") : undefined,
              searchTerms: [label, "theme", "appearance"],
              icon: <PaletteIcon className={ITEM_ICON_CLASS} />,
              titleTrailingContent: (
                <span className="flex shrink-0 items-center gap-2">
                  {(themeHalves?.[resolvedTheme] ?? getThemeDefinition(theme)?.id ?? null) === id ? (
                    <span className="text-xs text-muted-foreground/70">{t("palette.current")}</span>
                  ) : null}
                  <span className="flex items-center gap-1" aria-hidden>
                    {previews.map((preview) => (
                      <ThemePreviewCircle
                        key={preview.mode}
                        colors={preview.colors}
                        mode={preview.mode}
                        className="size-3 border-0"
                      />
                    ))}
                  </span>
                </span>
              ),
              run: async () => {
                const saved =
                  previews.length === 1 && id !== null
                    ? setThemeHalf(previews[0]!.mode, id)
                    : setTheme(id ?? appearanceMode);
                if (!saved) notifyThemeSaveFailure();
              },
            })),
          },
        ],
      }
    : null;

  const changeAppearanceItem: CommandPaletteSubmenuItem = {
    kind: "submenu",
    value: "action:change-appearance",
    searchTerms: ["change appearance", "light", "dark", "system", "mode", "toggle"],
    title: t("palette.changeAppearance"),
    icon: <MonitorIcon className={ITEM_ICON_CLASS} />,
    addonIcon: <MonitorIcon className={ADDON_ICON_CLASS} />,
    shortcutCommand: "appearance.cycle",
    groups: [
      {
        value: "appearance",
        label: t("palette.changeAppearance"),
        items: APPEARANCE_OPTIONS.map(({ mode, labelKey, icon: Icon }) => ({
          kind: "action",
          value: `appearance:${mode}`,
          title: t(labelKey),
          searchTerms: [mode, "appearance", "mode"],
          icon: <Icon className={ITEM_ICON_CLASS} />,
          titleTrailingContent:
            appearanceMode === mode ? (
              <span className="text-xs text-muted-foreground/70">{t("palette.current")}</span>
            ) : undefined,
          run: async () => {
            if (!setAppearanceMode(mode)) notifyThemeSaveFailure();
          },
        })),
      },
    ],
  };

  const changeStyleItem: CommandPaletteActionItem | null = LIQUID_GLASS_SUPPORTED
    ? {
        kind: "action",
        value: "action:change-style",
        searchTerms: ["change style", "liquid glass", "transparent", "translucent", "frosted"],
        title: t("palette.toggleLiquidGlass"),
        description:
          appearancePreset === "liquid-glass"
            ? t("palette.toDefaultStyle")
            : t("palette.toLiquidGlass"),
        icon: <PaletteIcon className={ITEM_ICON_CLASS} />,
        run: async () => {
          await updateClientSettings({
            appearancePreset: appearancePreset === "liquid-glass" ? "default" : "liquid-glass",
          });
        },
      }
    : null;

  const themeEditorItem: CommandPaletteActionItem = {
    kind: "action",
    value: "action:theme-editor",
    searchTerms: ["theme", "appearance", "colors", "palette", "customize"],
    title: t("palette.toggleThemeEditor"),
    icon: <PaletteIcon className={ITEM_ICON_CLASS} />,
    shortcutCommand: "themeEditor.toggle",
    run: async () => {
      toggleThemeEditorForTheme({
        theme,
        themeHalves,
        initialAppearance: resolvedTheme,
      });
    },
  };

  return { changeThemeItem, changeAppearanceItem, changeStyleItem, themeEditorItem };
}
