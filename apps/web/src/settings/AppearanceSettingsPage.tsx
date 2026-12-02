// Settings › Appearance (Wave 6-W3, Part 6): theme mode (System / Light / Dark), contrast, diff colors,
// reading width, font sizes, and reduced motion inside the [data-v1] boundary.
import { useLayoutEffect } from "react";
import { setV1Location, V1Boundary } from "@v1/surfaces";
import { AppearanceSettingsScreen } from "@v1/surfaces/settings";
import { SETTINGS_APPEARANCE_PATH, SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";

export { SETTINGS_APPEARANCE_PATH };

export function AppearanceSettingsMain() {
  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_APPEARANCE_PATH });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, []);
  return (
    <V1Boundary
      data-settings-page="appearance"
      style={{
        backgroundColor: "var(--background)",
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
