// GOAT 2 seam for v1 apps/web/src/components/ProviderUpdatesAction.tsx:
// Triggers the GOAT 1 parity Fleet Update modal (`UpdateEverythingDialog`).
// Fail-closed hidden across all entry points until the connected host confirms `fleet_update_check` support.
import { SettingsRow } from "./settings/settingsLayout";
import { ProviderUpdatesTriggerCore, type ProviderUpdatesActionProps } from "../updates/ProviderUpdatesTrigger.tsx";

export type { ProviderUpdatesActionProps };

export function ProviderUpdatesAction(props: ProviderUpdatesActionProps = {}) {
  return (
    <ProviderUpdatesTriggerCore
      {...props}
      renderSettingsRow={({ id, title, description, control }) => (
        <SettingsRow id={id} title={title} description={description} control={control} />
      )}
    />
  );
}
