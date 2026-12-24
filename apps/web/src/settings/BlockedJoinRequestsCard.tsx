// Settings > Account: the computers this one declined and still blocks, with the way to let one ask again. Nothing shows
// while none is blocked, or on a host that does not list them.
import { formatRemaining, useSecond } from "../auth/recoveryTime.ts";
import { unblockDeniedJoin, useDeniedJoins } from "../auth/deniedJoinsStore.ts";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { CARD_STYLE, CardHeader, MONO_TEXT, SECONDARY_BUTTON, disabledStyle } from "./projects/styles.tsx";

export function BlockedJoinRequestsCard() {
  const { denied } = useDeniedJoins();
  return denied.length > 0 ? <BlockedList /> : null;
}

function BlockedList() {
  const webT = useWebT();
  const { denied, clearing, failedId } = useDeniedJoins();
  const nowMs = useSecond();
  const blocked = denied.filter((entry) => entry.deniedUntilMs > nowMs);
  if (blocked.length === 0) return null;
  return (
    <section aria-label={webT("settings.account.recovery.blockedTitle")} data-blocked-joins="" style={CARD_STYLE}>
      <CardHeader title={webT("settings.account.recovery.blockedTitle")} description={webT("settings.account.recovery.blockedDetail")} />
      <ul style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 14 }}>
        {blocked.map((entry) => {
          const name = entry.name || webT("settings.account.recovery.blockedNoName");
          const busy = clearing.has(entry.id);
          return (
            <li key={entry.fingerprint} data-blocked-join={entry.id} style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0, flex: "1 1 240px" }}>
                <span style={{ ...text(13, INK, 600), overflowWrap: "anywhere" }}>{name}</span>
                <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
                  {webT("settings.account.recovery.blockedRow", {
                    time: formatRemaining(webT, entry.deniedUntilMs - nowMs, false),
                    count: entry.strikes,
                  })}
                </span>
                <span data-blocked-fingerprint="" style={{ ...text(12, MUTED), ...MONO_TEXT }}>{entry.fingerprint}</span>
                {failedId === entry.id ? (
                  <span role="alert" style={text(12, "var(--signal-danger, var(--goat2-danger))")}>{webT("settings.account.recovery.unblockFailed")}</span>
                ) : null}
              </div>
              <button
                type="button"
                data-unblock-join={entry.id}
                aria-label={webT("settings.account.recovery.unblock") + ": " + name}
                disabled={busy}
                onClick={() => void unblockDeniedJoin(entry)}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                {webT("settings.account.recovery.unblock")}
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
