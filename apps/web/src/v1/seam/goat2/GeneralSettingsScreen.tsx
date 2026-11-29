// GOAT 2's Settings > General page (P3-R): v1's ToolCallVisibilityRow (lifted verbatim) in a v1 settings section, inside
// the toast providers v1's root mounts (routes/__root.tsx:164-168), as ProvidersSettingsScreen does. v1 shows this row in
// Settings > Beta (BetaSettingsPanel.tsx:82 @916b5ccc1b2); GOAT 2's Settings nav has no Beta section, so it lives on
// General until the owner decides otherwise (GOAT decision ffc302e0). The other v1 General rows are not carried yet.
import { SettingsPageContainer, SettingsSection } from "../../components/settings/settingsLayout";
import { ToolCallVisibilityRow } from "../../components/settings/ToolCallVisibilityRow";
import { AnchoredToastProvider, ToastProvider } from "../../components/ui/toast";

export function GeneralSettingsScreen() {
  return (
    <ToastProvider>
      <AnchoredToastProvider>
        <SettingsPageContainer>
          <SettingsSection id="general" title="General">
            <ToolCallVisibilityRow />
          </SettingsSection>
        </SettingsPageContainer>
      </AnchoredToastProvider>
    </ToastProvider>
  );
}
