// Settings › About (lane P6-A, PRD part6): version and build stamp, the updates note and the open-source notices, from
// v1's About pieces (seam goat2/AboutSettingsScreen.tsx) inside the v1 boundary.
import { useLayoutEffect } from "react";
import { AboutSettingsScreen, setV1Location, V1Boundary } from "@v1/surfaces";
import { SETTINGS_ABOUT_PATH, SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";

export { SETTINGS_ABOUT_PATH };

export function AboutSettingsMain() {
  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_ABOUT_PATH });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, []);
  return (
    <V1Boundary
      data-settings-page="about"
      style={{ backgroundColor: "var(--background)", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, minWidth: 0, paddingBlock: 28 }}
    >
      <AboutSettingsScreen />
    </V1Boundary>
  );
}
