// Settings › Shortcuts (W6-W4): Verbatim GOAT 1 KeybindingsSettingsPanel inside the [data-v1] boundary.
import { ShortcutsSettingsScreen, V1Boundary } from "../surfaces.ts";
import { SETTINGS_KEYBINDINGS_PATH } from "./SettingsMode.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_KEYBINDINGS_PATH };

export function ShortcutsSettingsMain({ hash }: { readonly hash?: string | undefined }) {
  useSettingsV1Location(SETTINGS_KEYBINDINGS_PATH, hash);
  return (
    <V1Boundary
      data-settings-page="keybindings"
      style={{
        backgroundColor: "var(--background)",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        height: "100%",
      }}
    >
      <ShortcutsSettingsScreen />
    </V1Boundary>
  );
}
