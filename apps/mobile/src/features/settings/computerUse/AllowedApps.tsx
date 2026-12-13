import type { EnvironmentId } from "@goat2/contracts";
import { AppText as Text } from "../../../components/ui/AppText";
import { useSafeGT } from "../../../i18n/safeGT";
import { SettingsRow } from "../components/SettingsRow";
import type { ScopedMobileSettingsTarget } from "../settings-scoped-server";

export function AllowedApps({
  targets,
  disabled,
  onRemove,
}: {
  targets: readonly ScopedMobileSettingsTarget[];
  disabled: boolean;
  onRemove: (environmentId: EnvironmentId, app: string) => void;
}) {
  const gt = useSafeGT();
  return (
    <>
      <Text className="px-4 py-2 text-sm text-foreground-muted">{gt("Allowed apps")}</Text>
      {targets.every((target) => target.settings.cuaAllowedApps.length === 0) ? (
        <Text className="px-4 py-2 text-sm text-foreground-muted">
          {gt("No apps always allowed.")}
        </Text>
      ) : null}
      {targets.flatMap((target) =>
        target.settings.cuaAllowedApps.map((app) => (
          <SettingsRow
            key={`${target.environment.environmentId}:${app}`}
            icon="desktopcomputer"
            label={gt("Remove {app}", { app })}
            value={target.environment.label}
            disabled={disabled}
            onPress={() => onRemove(target.environment.environmentId, app)}
          />
        )),
      )}
    </>
  );
}
