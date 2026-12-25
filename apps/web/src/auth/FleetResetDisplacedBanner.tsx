// Says that a fleet reset on another computer took this one off the account, who did it and when. It is a security notice:
// on the sign-in gate and in Settings it cannot be closed. The app's corner shows it too while neither of them does.
import { useState, useSyncExternalStore } from "react";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { TriangleAlertIcon } from "../solarEntry.ts";
import type { CloudFleetResetDisplaced } from "./cloudAccountCodec.ts";
import { formatMoment } from "./recoveryTime.ts";

const DISMISSED_STORAGE_KEY = "goat2:fleet-reset-displaced-seen";
let placed = 0;
const listeners = new Set<() => void>();

function watch(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function place(): () => void {
  placed += 1;
  for (const listener of [...listeners]) listener();
  return () => {
    placed -= 1;
    for (const listener of [...listeners]) listener();
  };
}

const isPlaced = () => placed > 0;
const notPlaced = () => false;

function Notice({ displaced, onDismiss }: { readonly displaced: CloudFleetResetDisplaced; readonly onDismiss?: () => void }) {
  const tr = useWebT();
  const locale = useWebLocale();
  const time = formatMoment(displaced.displacedAtMs, locale);
  const machine = displaced.actorNodeName;
  return (
    <div
      role="alert"
      data-fleet-reset-displaced=""
      style={{
        display: "flex",
        gap: 12,
        wordBreak: "keep-all",
        padding: "14px 16px",
        borderRadius: "var(--radius-row)",
        border: "1px solid var(--goat2-danger-border)",
        backgroundColor: "var(--surface-popover, var(--goat2-surface))",
        color: "var(--fg-primary, var(--goat2-ink))",
      }}
    >
      <TriangleAlertIcon size={16} style={{ flexShrink: 0, marginTop: 2, color: "var(--signal-danger, var(--goat2-danger))" }} />
      <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
        <span style={{ fontSize: 13, lineHeight: "20px", fontWeight: 600 }}>{tr("authGate.recovery.displacedTitle")}</span>
        <span style={{ fontSize: 12, lineHeight: "18px", color: "var(--fg-muted, var(--goat2-muted))", overflowWrap: "anywhere" }}>
          {machine ? tr("authGate.recovery.displacedBody", { machine, time }) : tr("authGate.recovery.displacedNoName", { time })}
        </span>
        {onDismiss ? (
          <button type="button" className="goat2-modal-btn" data-fleet-reset-displaced-dismiss="" onClick={onDismiss} style={{ alignSelf: "flex-start", marginTop: 6 }}>
            {tr("authGate.recovery.repDismiss")}
          </button>
        ) : null}
      </div>
    </div>
  );
}

export function FleetResetDisplacedBanner({ displaced }: { readonly displaced: CloudFleetResetDisplaced }) {
  useSyncExternalStore(place, notPlaced, notPlaced);
  return <Notice displaced={displaced} />;
}

function readSeen(): string | null {
  try {
    return globalThis.localStorage?.getItem(DISMISSED_STORAGE_KEY) ?? null;
  } catch {
    return null;
  }
}

/** The same notice for the app's corner, which can be closed there once per reset. */
export function useDisplacedCornerNotice(displaced: CloudFleetResetDisplaced | null) {
  const elsewhere = useSyncExternalStore(watch, isPlaced, notPlaced);
  const [seen, setSeen] = useState(readSeen);
  if (displaced === null || elsewhere || seen === String(displaced.displacedAtMs)) return null;
  const dismiss = () => {
    const key = String(displaced.displacedAtMs);
    setSeen(key);
    try {
      globalThis.localStorage?.setItem(DISMISSED_STORAGE_KEY, key);
    } catch {
      // Without storage it shows again after a reload.
    }
  };
  return <Notice displaced={displaced} onDismiss={dismiss} />;
}
