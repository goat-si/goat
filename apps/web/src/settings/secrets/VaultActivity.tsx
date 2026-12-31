import { useRef, useState } from "react";
import type { VaultAuditEntry } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { useWebT, type WebLocale, type WebTranslationKey } from "../../i18n/index.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { CARD_STYLE, disabledStyle, SECONDARY_BUTTON } from "../projects/styles.tsx";
import type { SecretsCopy } from "./copy.ts";
import { formatSecretTimestamp, type SecretEntry } from "./types.ts";
import { readActivity } from "./vaultReads.ts";

const ACTION_LABEL: Readonly<Record<string, WebTranslationKey>> = {
  created: "settings.secrets.activity.created",
  changed: "settings.secrets.activity.changed",
  revealed: "settings.secrets.activity.revealed",
  filled: "settings.secrets.activity.filled",
  code_shown: "settings.secrets.activity.codeShown",
  refused: "settings.secrets.activity.refused",
  deleted: "settings.secrets.activity.deleted",
};

interface Activity {
  readonly entries: readonly VaultAuditEntry[];
  readonly nextCursor: string | null;
  readonly busy: boolean;
  readonly error: string | null;
}

const NOTHING: Activity = { entries: [], nextCursor: null, busy: true, error: null };

/** The activity as far as it was read. Opening it again starts from the newest line. */
export function useVaultActivity() {
  const client = useOptionalHostClient();
  const [activity, setActivity] = useState<Activity>(NOTHING);
  const reads = useRef(0);
  const read = async (from: Activity) => {
    const own = ++reads.current;
    setActivity({ ...from, busy: true, error: null });
    const page = await readActivity(client, from.nextCursor);
    if (own !== reads.current) return;
    setActivity(page.ok
      ? { entries: [...from.entries, ...page.value.entries], nextCursor: page.value.nextCursor, busy: false, error: null }
      : { ...from, busy: false, error: page.message });
  };
  return { activity, open: () => void read(NOTHING), more: () => void read(activity) };
}

export function VaultActivity({ activity, secrets, copy, locale, onMore }: {
  readonly activity: Activity;
  readonly secrets: readonly SecretEntry[];
  readonly copy: SecretsCopy;
  readonly locale: WebLocale;
  readonly onMore: () => void;
}) {
  const webT = useWebT();
  const names = new Map(secrets.map((entry) => [entry.id, entry.name]));
  const { entries, nextCursor, busy, error } = activity;
  const label = ({ action, origin }: VaultAuditEntry) =>
    action === "filled" && origin ? webT("settings.secrets.activity.filledOn", { site: origin }) : webT(ACTION_LABEL[action] ?? "settings.secrets.activity.other");
  return (
    <>
      <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.secrets.activity.hint")}</p>
      {entries.length > 0 ? (
        <ul className="goat2-vault-rows" style={{ ...CARD_STYLE, gap: 0, listStyle: "none", margin: 0, padding: 0 }}>
          {entries.map((entry, index) => (
            <li key={index} data-vault-activity={entry.action} style={{ alignItems: "baseline", display: "grid", gap: 16, gridTemplateColumns: "minmax(0, 1fr) auto", padding: "10px 16px" }}>
              <span style={{ ...text(13, INK), minWidth: 0, overflowWrap: "anywhere" }}>
                <span style={{ fontWeight: 600 }}>{names.get(entry.itemId ?? "") ?? webT("settings.secrets.activity.goneEntry")}</span>{" "}
                <span style={{ color: MUTED }}>{label(entry)}{entry.threadId ? " · " + webT("settings.secrets.activity.byAgent") : null}</span>
              </span>
              <time dateTime={entry.at} style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>{formatSecretTimestamp(entry.at, locale)}</time>
            </li>
          ))}
        </ul>
      ) : busy ? (
        <span role="status" style={text(12, MUTED)}>{webT("settings.secrets.activity.loading")}</span>
      ) : error ? null : (
        <div style={{ ...CARD_STYLE, ...text(13, MUTED) }}>{webT("settings.secrets.activity.empty")}</div>
      )}
      {error ? <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}><HostErrorText message={error} /></div> : null}
      {error || nextCursor ? (
        <button type="button" data-secret-btn="secondary" disabled={busy} onClick={(event) => {
          // This button can go away with the answer.
          event.currentTarget.closest("section")?.focus({ preventScroll: true });
          onMore();
        }} style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy), alignSelf: "flex-start" }}>
          {error ? copy.retryButton : webT("settings.secrets.activity.more")}
        </button>
      ) : null}
    </>
  );
}
