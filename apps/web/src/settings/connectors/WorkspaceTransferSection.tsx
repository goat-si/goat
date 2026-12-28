// Settings > Connectors: whether full access checks Google Workspace data too, and the chats that a mark limits.
import { useRef, useState, useSyncExternalStore } from "react";
import type { GoogleWorkspaceMark } from "@goat2/contracts-rs";
import { SettingsRow, SettingsSection } from "../../components/settings/settingsLayout.tsx";
import { Switch } from "../../components/ui/switch.tsx";
import type { HostClient } from "../../host/client.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import "../../i18n/groups/workspaceTransfer.ts";
import { useWebT } from "../../i18n/index.ts";
import { WorkspaceMarkReview } from "../../workspace-transfer/WorkspaceMarkReview.tsx";
import { readWorkspaceMarks } from "../../workspace-transfer/workspaceMarks.ts";
import { workspaceAppNames } from "../../workspace-transfer/workspaceRefusal.ts";

interface TransferState {
  /** null until the settings arrive. */
  readonly on: boolean | null;
  /** null: not read yet, or the host does not say. */
  readonly marks: readonly GoogleWorkspaceMark[] | null;
}

interface TransferStore {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly get: () => TransferState;
}

const UNKNOWN: TransferState = { on: null, marks: null };
const NONE: TransferStore = { subscribe: () => () => {}, get: () => UNKNOWN };
const stores = new WeakMap<HostClient, TransferStore>();

/** The switch as the host has it. A change of it also changes which chats a mark limits, so they are read again. */
function transferStore(client: HostClient | null): TransferStore {
  if (client === null) return NONE;
  let store = stores.get(client);
  if (store) return store;
  let state = UNKNOWN;
  store = {
    subscribe: (onChange) => {
      let isLive = true;
      const show = (next: Partial<TransferState>) => {
        if (!isLive) return;
        state = { ...state, ...next };
        onChange();
      };
      const stop = client.watchSettings((settings) => {
        const on = settings === null ? null : settings.enforceWorkspaceTransferInFullAccess === true;
        if (on !== null && (on !== state.on || state.marks === null)) void readWorkspaceMarks().then((marks) => show({ marks }));
        show({ on });
      });
      return () => {
        isLive = false;
        stop();
      };
    },
    get: () => state,
  };
  stores.set(client, store);
  return store;
}

export function WorkspaceTransferSection() {
  const t = useWebT();
  const client = useOptionalHostClient();
  const store = transferStore(client);
  const { on, marks } = useSyncExternalStore(store.subscribe, store.get, store.get);
  const [pending, setPending] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Only the answer to the last change counts.
  const saves = useRef(0);
  if (pending !== null && pending === on) setPending(null);
  if (client === null) return null;

  const change = async (next: boolean) => {
    const save = ++saves.current;
    setPending(next);
    setError(null);
    const failed = await client.updateSettings({ enforceWorkspaceTransferInFullAccess: next }).then(
      (result) => (result.ok ? null : result.error?.message || t("workspaceTransfer.setting.saveFailed")),
      () => t("workspaceTransfer.setting.saveFailed"),
    );
    if (failed === null || save !== saves.current) return;
    setPending(null);
    setError(failed);
  };

  const title = t("workspaceTransfer.setting.title");
  return (
    <SettingsSection id="workspace-transfer" title={t("workspaceTransfer.section")}>
      <SettingsRow
        title={title}
        description={t("workspaceTransfer.setting.description")}
        control={<Switch aria-label={title} data-workspace-transfer-switch="" checked={pending ?? on ?? false} disabled={on === null || pending !== null} onCheckedChange={(next) => void change(next)} />}
      >
        {error !== null ? <p role="alert" className="mt-2 text-xs text-muted-foreground"><HostErrorText message={error} /></p> : null}
      </SettingsRow>
      {marks !== null && marks.length > 0 ? (
        <SettingsRow title={t("workspaceTransfer.marks.title")} description={t("workspaceTransfer.marks.description")}>
          <ul data-workspace-marks="" className="m-0 my-3 flex max-h-80 list-none flex-col gap-3 overflow-y-auto p-0">
            {marks.map((mark) => (
              <li key={mark.threadId} data-workspace-mark={mark.threadId} className="flex flex-col gap-1.5">
                <span className="min-w-0 truncate text-sm text-foreground">{mark.title}</span>
                <span className="text-xs text-muted-foreground">{workspaceAppNames(mark.connectors)}</span>
                <WorkspaceMarkReview threadId={mark.threadId} />
              </li>
            ))}
          </ul>
        </SettingsRow>
      ) : null}
    </SettingsSection>
  );
}
