import type { EnvironmentId } from "@goat2/contracts";
import { View } from "react-native";

import { ListRowLayout } from "../../../components/ui/ListRowLayout";
import type { AppSymbolName } from "../../../components/ui/AppSymbol";
import { useSafeGT } from "../../../i18n/safeGT";
import { SettingsSection } from "../components/SettingsSection";
import {
  LIVE_ACCESS_SURFACES,
  liveAccessModeLabel,
  liveAccessSurfaceLabel,
  type Goat2LiveAccessSurface,
  type MobileRemoteLiveAccess,
} from "./remoteLiveAccess.logic";
import { useRemoteLiveAccess } from "./useRemoteLiveAccess";

const SURFACE_ICON: Readonly<Record<Goat2LiveAccessSurface, AppSymbolName>> = {
  devices: "iphone",
  desktop: "desktopcomputer",
  browser: "globe",
};

/** The paired host's remote live access, read-only: a paired phone cannot change it (#4818). */
export function RemoteLiveAccessSection(props: {
  readonly environmentId: EnvironmentId;
  readonly machine: string;
}) {
  const access = useRemoteLiveAccess(props.environmentId, true);
  return <RemoteLiveAccessSectionView machine={props.machine} access={access} />;
}

export function RemoteLiveAccessSectionView(props: {
  readonly machine: string;
  readonly access: MobileRemoteLiveAccess;
}) {
  const gt = useSafeGT();
  const { access, machine } = props;
  // A GOAT 1 server has no such setting.
  if (access.status === "unsupported") return null;
  return (
    <SettingsSection
      title={gt("Live access on {machine}", { machine })}
      footer={
        access.status === "outdated"
          ? undefined
          : gt("What other machines and paired phones may watch or control. Change it in GOAT on {machine}.", {
              machine,
            })
      }
    >
      {access.status === "outdated" ? (
        <ListRowLayout
          icon="arrow.down.circle"
          label={gt("Update GOAT on {machine}", { machine })}
          description={gt(
            "This version does not limit live access from other devices. Update it to choose what they may watch and control.",
          )}
        />
      ) : access.status === "unavailable" ? (
        <ListRowLayout icon="exclamationmark.triangle" label={gt("Could not read live access")} />
      ) : (
        LIVE_ACCESS_SURFACES.map((surface, index) => {
          const label = liveAccessSurfaceLabel(surface, gt);
          const mode =
            access.status === "supported" ? liveAccessModeLabel(access.access[surface], gt) : undefined;
          return (
            <View
              key={surface}
              testID={`remote-live-access-${surface}`}
              accessible
              accessibilityLabel={mode === undefined ? label : `${label}, ${mode}`}
              className={index > 0 ? "border-t border-border-subtle" : undefined}
            >
              <ListRowLayout icon={SURFACE_ICON[surface]} label={label} detail={mode} />
            </View>
          );
        })
      )}
    </SettingsSection>
  );
}
