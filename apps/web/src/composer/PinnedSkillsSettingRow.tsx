import { SettingsRow } from "../components/settings/settingsLayout";
import { Switch } from "../components/ui/switch";
import { useWebT } from "../i18n/index.ts";
import { setShowPinnedSkillChips, useShowPinnedSkillChips } from "./pinnedSkills.ts";

export function PinnedSkillsSettingRow() {
  const t = useWebT();
  const showPinnedInComposer = useShowPinnedSkillChips();
  return (
    <SettingsRow
      title={t("settings.skillsMcp.showPinnedInComposerTitle")}
      description={t("settings.skillsMcp.showPinnedInComposerDescription")}
      control={
        <Switch
          aria-label={t("settings.skillsMcp.showPinnedInComposerTitle")}
          checked={showPinnedInComposer}
          onCheckedChange={(checked) => setShowPinnedSkillChips(Boolean(checked))}
        />
      }
    />
  );
}
