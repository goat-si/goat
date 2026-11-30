// GOAT 2 seam (W6-W4): Settings › Shortcuts — mounts GOAT 1's verbatim lifted KeybindingsSettingsPanel (@916b5ccc1b2)
// inside FallbackToastProviders (avoiding duplicate toasts when mounted under App's V1AppRootOverlay).
import { KeybindingsSettingsPanel } from "../../components/settings/KeybindingsSettings";
import { FallbackToastProviders } from "./V1AppRootOverlay";

export function ShortcutsSettingsScreen() {
  return (
    <FallbackToastProviders>
      <KeybindingsSettingsPanel />
    </FallbackToastProviders>
  );
}
