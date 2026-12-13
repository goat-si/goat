// Settings › Appearance (Wave 6-W3, Part 6): theme mode (System / Light / Dark), contrast, diff colors,
// reading width, font sizes, and reduced motion inside the [data-v1] boundary.
import { AppearanceSettingsScreen, V1Boundary } from "../surfaces.ts";
import { SETTINGS_APPEARANCE_PATH } from "./SettingsMode.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_APPEARANCE_PATH };

export function AppearanceSettingsMain() {
  useSettingsV1Location(SETTINGS_APPEARANCE_PATH);
  return (
    <V1Boundary
      data-settings-page="appearance"
      style={{
        backgroundColor: "var(--surface-well, var(--background))",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        overflow: "auto",
        paddingBlock: 28,
      }}
    >
      <AppearanceSettingsScreen />
    </V1Boundary>
  );
}
