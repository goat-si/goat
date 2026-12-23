// Screen sharing section for Settings › General: the privacy mask, with an example the real mask covers live.
import { Kbd } from "../../components/ui/kbd.tsx";
import { useWebT } from "../../i18n/index.ts";
import { shortcutLabelForCommand } from "../../keybindings.ts";
import { useResolvedKeybindings } from "../../keybindingsStore.ts";
import { isCssHighlightSupported } from "../../privacy/privacyMaskController.ts";
import { setPrivacyMaskEnabled, usePrivacyMaskEnabled } from "../../privacy/privacyMaskStore.ts";
import {
  V1SettingResetButton,
  V1SettingsRow,
  V1SettingsSection,
  V1SettingsSwitch,
} from "../../surfaces.settings.ts";

// Made-up values, one per kind of text the mask covers. No trailing punctuation: the scanner would skip the match.
const EXAMPLE_VALUES = ["alex@example.com", "/Users/alex/projects", "192.168.1.24"];

export function GeneralScreenSharingSection() {
  const webT = useWebT();
  const enabled = usePrivacyMaskEnabled();
  const supported = isCssHighlightSupported();
  const paletteShortcut = shortcutLabelForCommand(useResolvedKeybindings(), "commandPalette.toggle");

  return (
    <V1SettingsSection id="screen-sharing" title={webT("settings.general.screenSharing.sectionTitle")}>
      <V1SettingsRow
        id="privacy-mask"
        title={webT("settings.general.reading.privacyMaskTitle")}
        description={webT("settings.general.reading.privacyMaskDescription")}
        status={
          supported ? (
            <div className="space-y-1">
              <p data-privacy-mask-example="">
                {webT("settings.general.screenSharing.example", { sample: EXAMPLE_VALUES.join(" · ") })}
              </p>
              <p className="flex flex-wrap items-center gap-1.5">
                {webT("settings.general.screenSharing.paletteHint")}
                {paletteShortcut ? <Kbd>{paletteShortcut}</Kbd> : null}
              </p>
            </div>
          ) : (
            webT("settings.general.screenSharing.unsupported")
          )
        }
        resetAction={
          enabled && supported ? (
            <V1SettingResetButton
              label={webT("settings.general.reading.privacyMaskResetLabel")}
              onClick={() => setPrivacyMaskEnabled(false)}
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={enabled && supported}
            disabled={!supported}
            ariaLabel={webT("settings.general.reading.privacyMaskTitle")}
            onCheckedChange={setPrivacyMaskEnabled}
          />
        }
      />
    </V1SettingsSection>
  );
}
