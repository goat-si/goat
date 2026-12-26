// Settings > Security & System > Secrets: the switch of the Vault fence. Only a host on which it can be turned on reports it.
import { useRef, useState, useSyncExternalStore } from "react";
import type { VaultFenceHostStatus } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { CARD_STYLE, DANGER_TEXT, SettingRow } from "../projects/styles.tsx";

type FenceClient = Pick<HostClient, "watchHostStatus" | "watchSettings">;

interface FenceState {
  readonly status: VaultFenceHostStatus | null;
  /** null until the settings arrive. */
  readonly on: boolean | null;
}

interface FenceStore {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly get: () => FenceState;
}

const UNKNOWN: FenceState = { status: null, on: null };
const NONE: FenceStore = { subscribe: () => () => {}, get: () => UNKNOWN };
const stores = new WeakMap<FenceClient, FenceStore>();

function fenceStore(client: FenceClient | null): FenceStore {
  if (!client || typeof client.watchHostStatus !== "function" || typeof client.watchSettings !== "function") return NONE;
  let store = stores.get(client);
  if (store) return store;
  let state = UNKNOWN;
  store = {
    subscribe: (onChange) => {
      const show = (next: Partial<FenceState>) => {
        state = { ...state, ...next };
        onChange();
      };
      const stopStatus = client.watchHostStatus((status) => show({ status: status?.vaultFence ?? null }));
      const stopSettings = client.watchSettings((settings) => show({ on: settings === null ? null : settings.vaultFenceEnabled === true }));
      return () => {
        stopStatus();
        stopSettings();
      };
    },
    get: () => state,
  };
  stores.set(client, store);
  return store;
}

const CHANGES: readonly WebTranslationKey[] = [
  "settings.vaultFence.change.unfenced",
  "settings.vaultFence.change.tools",
  "settings.vaultFence.change.signIns",
  "settings.vaultFence.change.files",
  "settings.vaultFence.change.scripts",
  "settings.vaultFence.change.updates",
  "settings.vaultFence.change.claude",
  "settings.vaultFence.change.mcp",
  "settings.vaultFence.change.restart",
];

const NOTE = { ...text(12, MUTED), margin: 0, maxWidth: "65ch" } as const;
const COLUMN = { display: "flex", flexDirection: "column", gap: 4 } as const;

/** Whether the fence is on here. Then GOAT does not ask before every use of a secret. */
export function useVaultFenceIsOn(): boolean {
  const store = fenceStore(useOptionalHostClient());
  const { status, on } = useSyncExternalStore(store.subscribe, store.get, store.get);
  return status !== null && on === true;
}

export function VaultFenceCard() {
  const t = useWebT();
  const client = useOptionalHostClient();
  const store = fenceStore(client);
  const { status, on } = useSyncExternalStore(store.subscribe, store.get, store.get);
  const [pending, setPending] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Only the answer to the last change counts.
  const saves = useRef(0);
  // The choice shows at once and stays until the settings carry it.
  if (pending !== null && pending === on) setPending(null);
  if (client === null || status === null) return null;

  const change = async (next: boolean) => {
    const save = ++saves.current;
    setPending(next);
    setError(null);
    const failed = await client.updateSettings({ vaultFenceEnabled: next }).then(
      (result) => (result.ok ? null : result.error?.message || t("settings.vaultFence.saveFailed")),
      () => t("settings.vaultFence.saveFailed"),
    );
    if (failed === null || save !== saves.current) return;
    setPending(null);
    setError(failed);
  };

  const title = t("settings.vaultFence.title");
  const gaps = status.notEnforced ?? [];
  return (
    <section id="vault-fence" data-vault-fence="" aria-label={title} style={{ ...CARD_STYLE, gap: 10 }}>
      <SettingRow first label={title} description={t("settings.vaultFence.description")}>
        <Toggle on={pending ?? on ?? false} disabled={on === null || pending !== null} label={title} onChange={(next) => void change(next)} />
      </SettingRow>
      {/* Before the switch is used, and never folded away: this is what the fence does not do. */}
      <p data-vault-fence-limit="" style={{ ...NOTE, color: INK }}>{t("settings.vaultFence.limit")}</p>
      {error !== null ? (
        <p role="alert" style={{ ...text(12, DANGER_TEXT), margin: 0 }}>
          <HostErrorText message={error} />
        </p>
      ) : null}
      {on === true ? (
        <p role="status" data-vault-fence-count="" style={NOTE}>
          {t("settings.vaultFence.enforced", { count: status.enforced })}
        </p>
      ) : null}
      {on === true && gaps.length > 0 ? (
        <div data-vault-fence-gaps="" style={COLUMN}>
          <span style={text(12, INK, 500)}>{t("settings.vaultFence.gaps")}</span>
          <ul style={{ ...COLUMN, listStyle: "none", margin: 0, padding: 0 }}>
            {gaps.map((gap) => (
              <li key={gap.threadId} style={NOTE}>
                <span style={{ color: INK, display: "block" }}>{gap.title}</span>
                <HostErrorText message={gap.message} />
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      <details data-vault-fence-changes="">
        <summary className="cursor-pointer rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring" style={text(12, INK, 500)}>
          {t("settings.vaultFence.changes")}
        </summary>
        <ul style={{ ...COLUMN, margin: 0, paddingBlockStart: 6, paddingInlineStart: 16 }}>
          {CHANGES.map((key) => (
            <li key={key} style={NOTE}>{t(key)}</li>
          ))}
        </ul>
      </details>
    </section>
  );
}
