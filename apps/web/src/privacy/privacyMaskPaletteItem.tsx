// Command Palette action item for toggling Screen-Share Privacy Mask mode.
import { EyeIcon, EyeOffIcon } from "../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../components/CommandPalette.logic";
import type { WebTranslationKey, WebTranslationVars } from "../i18n/index.ts";
import { togglePrivacyMask } from "./privacyMaskStore.ts";

export function privacyMaskPaletteItem(
  enabled: boolean,
  t: (key: WebTranslationKey, vars?: WebTranslationVars) => string,
): CommandPaletteActionItem {
  const title = t("settings.general.reading.privacyMaskPaletteToggle");
  return {
    kind: "action",
    value: "action:privacy-mask-toggle",
    searchTerms: [
      title,
      t("settings.general.screenSharing.sectionTitle"),
      "privacy mask",
      "screen share",
      "redact",
      "blur",
      "hide",
      "sensitive",
      "demo",
      "presentation",
    ],
    title,
    description: enabled
      ? t("settings.general.reading.privacyMaskPaletteDisableDesc")
      : t("settings.general.reading.privacyMaskPaletteEnableDesc"),
    icon: enabled ? (
      <EyeOffIcon className={ITEM_ICON_CLASS} />
    ) : (
      <EyeIcon className={ITEM_ICON_CLASS} />
    ),
    run: async () => {
      togglePrivacyMask();
    },
  };
}
