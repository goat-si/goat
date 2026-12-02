// Settings › Shortcuts (W6-W4): Verbatim GOAT 1 KeybindingsSettingsPanel inside the [data-v1] boundary.
import { useLayoutEffect } from "react";
import { setV1Location, V1Boundary } from "@v1/surfaces";
import { ShortcutsSettingsScreen } from "@v1/surfaces/settings";
import { SETTINGS_KEYBINDINGS_PATH, SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";

export { SETTINGS_KEYBINDINGS_PATH };

export function ShortcutsSettingsMain({ hash }: { readonly hash?: string | undefined }) {
  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_KEYBINDINGS_PATH, ...(hash ? { hash } : {}) });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, [hash]);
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
