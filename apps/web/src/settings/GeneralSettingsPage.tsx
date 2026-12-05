// Settings › General (U-04): dedicated GOAT 2 wrapper inside V1Boundary, combining live HostSettings
// controls (GeneralSettingsScreen) with modular client-local sections (Reading & accessibility, Diff,
// Sidebar & navigation, Links & browser, Side-chat confirmation, Related settings) and in-page search.
import { useLayoutEffect, type ReactNode } from "react";
import {
  GeneralSettingsScreen,
  setV1Location,
  V1Boundary,
  V1SettingsRow,
  V1SettingsSection,
  V1SettingsSwitch,
} from "@v1/surfaces";
import { openWelcomeReplay } from "../onboarding/identityEditorStore.ts";
import { useWebT } from "../i18n/index.ts";
import {
  isMenuBarResidencySupported,
  setMenuBarResidencyEnabled,
  useMenuBarResidencyEnabled,
} from "../onboarding/residencyStore.ts";
import { SETTINGS_GENERAL_PATH, SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";
import type { SettingsPagePath } from "./settingsSearch.ts";
import { GeneralBrowserSection } from "./general/GeneralBrowserSection.tsx";
import { GeneralDevImportSection } from "./general/GeneralDevImportSection.tsx";
import { GeneralDiffSection } from "./general/GeneralDiffSection.tsx";
import { GeneralDisplayReadingSection } from "./general/GeneralDisplayReadingSection.tsx";
import { GeneralRelatedLinksSection } from "./general/GeneralRelatedLinksSection.tsx";
import { GeneralSettingsSearchBar } from "./general/GeneralSettingsSearchBar.tsx";
import { GeneralSideChatConfirmRow } from "./general/GeneralSideChatConfirmRow.tsx";
import { GeneralSidebarSection } from "./general/GeneralSidebarSection.tsx";

export { SETTINGS_GENERAL_PATH };

export interface GeneralSettingsMainProps {
  readonly hash?: string | undefined;
  readonly railCustomized?: boolean | undefined;
  readonly onResetRail?: (() => void) | undefined;
  readonly onOpenSettings?: ((path: SettingsPagePath, hash?: string) => void) | undefined;
  readonly showMenuBarResidency?: boolean | undefined;
  readonly renderModelPicker?: (props: {
    readonly selection: {
      readonly instanceId: string;
      readonly model: string;
      readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
    };
    readonly disabled: boolean;
    readonly onChange: (next: {
      readonly instanceId: string;
      readonly model: string;
      readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
    }) => void;
  }) => ReactNode;
}

function GeneralMenuBarResidencySection() {
  const webT = useWebT();
  const residencyEnabled = useMenuBarResidencyEnabled();

  return (
    <V1SettingsSection
      id="menu-bar-residency"
      title={webT("settings.general.residencySectionTitle")}
    >
      <V1SettingsRow
        id="menu-bar-residency-toggle"
        title={webT("settings.general.residencyTitle")}
        description={webT("settings.general.residencyDescription")}
        control={
          <V1SettingsSwitch
            checked={residencyEnabled}
            ariaLabel={webT("settings.general.residencyTitle")}
            onCheckedChange={(checked) => setMenuBarResidencyEnabled(checked)}
          />
        }
      />
    </V1SettingsSection>
  );
}

export function GeneralSettingsMain({
  hash,
  railCustomized = false,
  onResetRail,
  onOpenSettings,
  showMenuBarResidency = isMenuBarResidencySupported(),
  renderModelPicker,
}: GeneralSettingsMainProps = {}) {
  const webT = useWebT();
  // oxlint-disable-next-line goat/react-effect-budget -- sync lifted v1 router location and hash for SettingsPageLead and #hash scroll targets
  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_GENERAL_PATH, ...(hash ? { hash } : {}) });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, [hash]);

  return (
    <V1Boundary
      data-settings-page="general"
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
      <GeneralSettingsScreen
        {...(renderModelPicker ? { renderModelPicker } : {})}
        topSlot={<GeneralSettingsSearchBar onOpenSettings={onOpenSettings} />}
        afterGeneralSlot={
          <>
            <V1SettingsSection id="welcome" title={webT("welcome.flow.dialog")}><button type="button" onClick={openWelcomeReplay}>{webT("welcome.flow.replay")}</button></V1SettingsSection>
            <GeneralDevImportSection />
            {showMenuBarResidency ? <GeneralMenuBarResidencySection /> : null}
            <GeneralDisplayReadingSection />
            <GeneralDiffSection />
            <GeneralSidebarSection railCustomized={railCustomized} onResetRail={onResetRail} />
            <GeneralBrowserSection />
          </>
        }
        confirmationsExtraRows={<GeneralSideChatConfirmRow />}
        afterConfirmationsSlot={<GeneralRelatedLinksSection onOpenSettings={onOpenSettings} />}
      />
    </V1Boundary>
  );
}
